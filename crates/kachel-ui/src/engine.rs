//! The engine of a shell as its inspector reports it (ADR 0110): the engine the code runs on and the state of the change to
//! compiled code, for the `backend` and `backend.change` methods. kachel-ui knows nothing of the JIT: the command that runs
//! the shell fills the state and reads the request, both as plain data shared by `Rc`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::{json, Value as Json};

/// What `backend` answers (ADR 0110).
#[derive(Clone, Debug, PartialEq)]
pub struct EngineState {
    /// `interpreter` or `jit`: the engine the code of the session runs on now.
    pub running: &'static str,
    /// `none` (no change is made, or none has been asked for yet), `compiling`, `done`, `refused` or `failed`.
    pub change: &'static str,
    /// The instances that the change compiled, when it is `done`.
    pub instances: Option<usize>,
    /// The diagnostic that explains a change that is `refused` (W0025) or `failed`: W0011 for a refused construct, E0026 for
    /// a panic of the compile. It is JSON.
    pub reason: Option<Json>,
}

impl Default for EngineState {
    fn default() -> Self {
        EngineState { running: "interpreter", change: "none", instances: None, reason: None }
    }
}

/// The engine of one generation of a shell. Clones share the state and the request.
#[derive(Clone, Default)]
pub struct Engine {
    state: Rc<RefCell<EngineState>>,
    /// Whether `backend.change` asks for the change (`KACHEL_CHANGE_AT=ask`): a run that changes by itself does not.
    asks: Rc<Cell<bool>>,
    asked: Rc<Cell<bool>>,
}

impl Engine {
    /// An engine in state `state`. `asks`: the change waits for `backend.change` (`KACHEL_CHANGE_AT=ask`).
    pub fn new(state: EngineState, asks: bool) -> Engine {
        let engine = Engine::default();
        *engine.state.borrow_mut() = state;
        engine.asks.set(asks);
        engine
    }

    /// Changes the state, by the command that runs the shell.
    pub fn update(&self, change: impl FnOnce(&mut EngineState)) {
        change(&mut self.state.borrow_mut());
    }

    /// The state now.
    pub fn state(&self) -> EngineState {
        self.state.borrow().clone()
    }

    /// Whether `backend.change` has been asked for since the command last looked at it (it is not reset: a change happens
    /// once, and an asked change that has begun is no longer pending).
    pub fn asked(&self) -> bool {
        self.asked.get()
    }

    /// The answer of `backend`.
    pub fn backend_json(&self) -> Json {
        let state = self.state.borrow();
        json!({
            "running": state.running,
            "change": state.change,
            "instances": state.instances,
            "reason": state.reason.clone().unwrap_or(Json::Null),
        })
    }

    /// `backend.change`: asks for the change now, when the run waits for it and has not changed yet. The answer is the
    /// state as it is at once: the loop changes at the start of its next iteration, which the next request sees.
    pub fn request_change(&self) -> Json {
        if self.asks.get() && self.state.borrow().change == "none" {
            self.asked.set(true);
        }
        self.backend_json()
    }
}
