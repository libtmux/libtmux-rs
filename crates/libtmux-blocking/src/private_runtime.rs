use crate::Error;

pub(crate) fn run<T>(operation: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    operation()
}
