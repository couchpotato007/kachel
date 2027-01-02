//! The leak check of `KACHEL_LEAK_CHECK=1` (ADR 0054, point 6): at exit, every heap object of the process must have been
//! freed. The golden harness sets the variable for every case, on both backends.

/// The message of a leak check that found `live` objects still alive, or `None` when none is alive.
pub fn leak_message(live: usize) -> Option<String> {
    (live > 0).then(|| format!("error[E0026]: internal error: {live} objects leaked"))
}

#[cfg(test)]
mod tests {
    use super::leak_message;

    #[test]
    fn no_live_object_is_no_leak() {
        assert_eq!(leak_message(0), None);
    }

    #[test]
    fn live_objects_at_exit_are_named_as_an_internal_error() {
        assert_eq!(leak_message(3).as_deref(), Some("error[E0026]: internal error: 3 objects leaked"));
    }
}
