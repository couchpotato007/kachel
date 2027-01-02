//! The program and its monomorphized form can be read by another thread (the compile of a running shell, #277).

use crate::{MonoProgram, Program};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn programs_are_send_and_sync() {
    assert_send_sync::<Program>();
    assert_send_sync::<MonoProgram>();
    assert_send_sync::<std::sync::Arc<Program>>();
}
