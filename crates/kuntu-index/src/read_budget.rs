use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{IndexError, KuntuIndex, Result};

// Bound one consumer operation, including unqualified rows visited by SQLite
// before a scoped posting query can yield its first row.
const SHARED_READ_TIMEOUT: Duration = Duration::from_millis(1500);
const VM_STEPS_PER_CHECK: i32 = 1000;
const VM_CHECK_BUDGET: u32 = 8000;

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
}

impl Drop for ReadHooks<'_> {
  fn drop(&mut self) {
    let _ = self.connection.progress_handler(0, None::<fn() -> bool>);
    let _ = self.connection.busy_timeout(self.busy_timeout);
  }
}

impl KuntuIndex {
  pub(crate) fn with_read_budget<T>(
    &self,
    read: impl FnOnce(&dyn Fn() -> Result<()>) -> Result<T>,
  ) -> Result<T> {
    if !self.shared {
      return read(&|| Ok(()));
    }
    let now = Instant::now();
    let deadline = now + SHARED_READ_TIMEOUT;
    let budget = ReadBudget {
      cancelled: self.cancel.clone(),
      deadline: self
        .operation_deadline
        .map_or(deadline, |host| host.min(deadline)),
      exhausted: Arc::new(AtomicBool::new(false)),
    };
    budget.check()?;
    let connection = &self.conn.raw;
    let busy_ms = connection.query_row("PRAGMA busy_timeout", [], |row| row.get::<_, i64>(0))?;
    let hooks = ReadHooks {
      connection,
      busy_timeout: Duration::from_millis(u64::try_from(busy_ms).unwrap_or_default()),
    };
    connection.busy_timeout(
      hooks
        .busy_timeout
        .min(budget.deadline.saturating_duration_since(Instant::now())),
    )?;
    let callback = budget.clone();
    let mut remaining_checks = VM_CHECK_BUDGET;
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
