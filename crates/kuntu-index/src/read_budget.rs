use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{IndexError, KuntuIndex, Result};

// Bound one consumer operation, including unqualified rows visited by SQLite
// before a scoped posting query can yield its first row.
const SHARED_READ_TIMEOUT: Duration = Duration::from_millis(1500);
const VM_STEPS_PER_CHECK: i32 = 1000;
const VM_CHECK_BUDGET: u32 = 8000;
const COUNT_TIMEOUT: Duration = Duration::from_millis(250);
const COUNT_VM_CHECK_BUDGET: u32 = 1000;
const BUSY_RETRY_INTERVAL: Duration = Duration::from_millis(2);

#[derive(Clone)]
struct ReadBudget {
  cancelled: Arc<AtomicBool>,
  exhausted: Arc<AtomicBool>,
  deadline: Instant,
}

impl ReadBudget {
  fn check(&self) -> Result<()> {
    if self.cancelled.load(Ordering::Acquire) {
      Err(IndexError::Cancelled)
    } else if Instant::now() >= self.deadline {
      Err(IndexError::ReadDeadlineExceeded)
    } else if self.exhausted.load(Ordering::Acquire) {
      Err(IndexError::ReadBudgetExceeded)
    } else {
      Ok(())
    }
  }
}

struct ReadHooks<'a> {
  connection: &'a rusqlite::Connection,
  busy_timeout: Duration,
  previous_busy_budget: Option<ReadBudget>,
}

thread_local! {
  // rusqlite accepts a function pointer for busy handlers. The connection
  // and its synchronous callback stay on the thread running the read.
  static BUSY_BUDGET: RefCell<Option<ReadBudget>> = const { RefCell::new(None) };
}

fn retry_busy(_: i32) -> bool {
  BUSY_BUDGET.with_borrow(|budget| {
    let Some(budget) = budget else { return false };
    if budget.check().is_err() {
      return false;
    }
    let delay = BUSY_RETRY_INTERVAL.min(budget.deadline.saturating_duration_since(Instant::now()));
    if delay.is_zero() {
      return false;
    }
    std::thread::sleep(delay);
    budget.check().is_ok()
  })
}

impl Drop for ReadHooks<'_> {
  fn drop(&mut self) {
    let _ = self.connection.progress_handler(0, None::<fn() -> bool>);
    let _ = self.connection.busy_timeout(self.busy_timeout);
    let _ = BUSY_BUDGET.replace(self.previous_busy_budget.take());
  }
}

impl KuntuIndex {
  pub(crate) fn shared_read_deadline(&self) -> Instant {
    let deadline = Instant::now() + SHARED_READ_TIMEOUT;
    self
      .operation_deadline
      .map_or(deadline, |host| host.min(deadline))
  }

  pub(crate) fn with_read_budget<T>(
    &self,
    read: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<T>,
  ) -> Result<T> {
    self.with_read_budget_until(self.shared_read_deadline(), read)
  }

  pub(crate) fn with_read_budget_until<T>(
    &self,
    deadline: Instant,
    read: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<T>,
  ) -> Result<T> {
    self.with_read_limits(deadline, VM_CHECK_BUDGET, read)
  }

  pub(crate) fn with_count_budget<T>(
    &self,
    deadline: Instant,
    read: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<T>,
  ) -> Result<T> {
    self.with_read_limits(
      deadline.min(Instant::now() + COUNT_TIMEOUT),
      COUNT_VM_CHECK_BUDGET,
      read,
    )
  }

  fn with_read_limits<T>(
    &self,
    deadline: Instant,
    max_checks: u32,
    read: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<T>,
  ) -> Result<T> {
    if !self.shared {
      return read(&|| Ok(()));
    }
    let budget = ReadBudget {
      cancelled: self.cancel.clone(),
      deadline,
      exhausted: Arc::new(AtomicBool::new(false)),
    };
    budget.check()?;
    let connection = &self.conn.raw;
    let busy_ms = connection.query_row("PRAGMA busy_timeout", [], |row| row.get::<_, i64>(0))?;
    let hooks = ReadHooks {
      connection,
      busy_timeout: Duration::from_millis(u64::try_from(busy_ms).unwrap_or_default()),
      previous_busy_budget: BUSY_BUDGET.replace(Some(budget.clone())),
    };
    connection.busy_timeout(Duration::ZERO)?;
    connection.busy_handler(Some(retry_busy))?;
    let callback = budget.clone();
    let mut remaining_checks = max_checks;
    connection.progress_handler(
      VM_STEPS_PER_CHECK,
      Some(move || {
        #[cfg(all(test, unix))]
        crate::m2_tests::on_shared_read_progress();
        remaining_checks = remaining_checks.saturating_sub(1);
        if remaining_checks == 0 {
          callback.exhausted.store(true, Ordering::Release);
        }
        callback.check().is_err()
      }),
    )?;

    let result = read(&|| budget.check());
    drop(hooks);
    match result {
      Ok(value) => {
        budget.check()?;
        Ok(value)
      }
      Err(IndexError::Engine(rusqlite::Error::SqliteFailure(error, _)))
        if matches!(
          error.code,
          rusqlite::ErrorCode::OperationInterrupted | rusqlite::ErrorCode::DatabaseBusy
        ) =>
      {
        budget.check()?;
        result
      }
      Err(error) => Err(error),
    }
  }
}
