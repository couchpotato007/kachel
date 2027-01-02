//! Where the render side of a shell lives (ADR 0078): beside the program on one thread (a headless run, in turns), or on a
//! thread of its own with its own event loop (a run on a display), which never waits for the program. The program side uses
//! both through `Render`. It outlives the generations of a hot reload: the surfaces and their motion go on in between.

use std::collections::{BTreeMap, VecDeque};
use std::os::fd::OwnedFd;
use std::panic::resume_unwind;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use calloop::generic::Generic;
use calloop::ping::{make_ping, Ping};
use calloop::{channel, EventLoop, Interest, Mode, PostAction};
use kachel_ir::Runtime;
use kachel_lock::Granted;

use crate::backend::{Display, SurfaceBackend};
use crate::message::{Answer, Question, ToProgram, ToRender};
use crate::render_side::RenderSide;

/// The stack of the render thread. Its walks recurse over the node trees, as those of the program's thread do.
const STACK: usize = 64 << 20;

/// The outputs of a display, by name, as niri describes them.
type Outputs = BTreeMap<String, niri_ipc::Output>;

/// What a render side is started with, read once per run.
#[derive(Debug, Clone, Default)]
pub struct RenderSettings {
    /// Reduce Motion (#124).
    pub reduced_motion: bool,
    /// The file of the frame log (`KACHEL_FRAME_LOG`, #126). One that cannot be opened prints W0016 and the run goes on.
    pub frame_log: Option<PathBuf>,
}

/// The render side of a shell, on this thread or on its own.
pub struct Render<B: SurfaceBackend>(Place<B>);

enum Place<B: SurfaceBackend> {
    Here(Box<RenderSide<B>>),
    Thread(Link),
}

fn side<B: SurfaceBackend>(backend: B, settings: &RenderSettings) -> RenderSide<B> {
    let mut side = RenderSide::new(backend);
    side.set_reduced_motion(settings.reduced_motion);
    if let Some(path) = &settings.frame_log {
        side.log_frames(path);
    }
    side
}

impl<B: SurfaceBackend> Render<B> {
    /// Whether the display of a render thread had outputs when it was connected (ADR 0117, #309). The outputs of the connection
    /// are not sent again unless they change, so a program that shows nothing would never learn them: its watchdog reads this.
    pub fn has_outputs(&self) -> bool {
        matches!(&self.0, Place::Thread(link) if !link.outputs.is_empty())
    }

    /// Unlocks the session with `granted` and ends the render side (ADR 0117). On a render thread the thread gives its display
    /// to the unlock and ends; a thread that is gone gives an Err, not a hang.
    pub fn unlock(self, granted: Granted) -> Result<(), String> {
        match self.0 {
            Place::Here(side) => side.into_backend().unlock(granted),
            Place::Thread(mut link) => link.unlock(granted),
        }
    }

    /// A render side on the thread of the program, on `backend`.
    pub fn here(backend: B, settings: &RenderSettings) -> Render<B> {
        Render(Place::Here(Box::new(side(backend, settings))))
    }

    /// The backend of a render side on this thread.
    pub(crate) fn backend(&self) -> Option<&B> {
        match &self.0 {
            Place::Here(side) => Some(side.backend()),
            Place::Thread(_) => None,
        }
    }

    /// Starts a generation of the program on `runtime`, before its `main` runs: the loop of the runtime wakes for the
    /// messages of the render thread from now on, and knows the outputs of the display.
    pub(crate) fn attach(&mut self, runtime: &mut Runtime<'_>) {
        if let Place::Thread(link) = &mut self.0 {
            link.attach(runtime);
        }
    }

    /// Tells the render side something. On this thread it is applied at once, and drawn by `frame`.
    pub(crate) fn apply(&mut self, message: ToRender) {
        match &mut self.0 {
            Place::Here(side) => side.apply(message),
            Place::Thread(link) => link.send(Command::Render(message)),
        }
    }

    /// Whether a surface shows a shader that reads the time (M7-07): only a render side on this thread can tell.
    pub(crate) fn ticking(&self) -> bool {
        match &self.0 {
            Place::Here(side) => side.ticking(),
            _ => false,
        }
    }

    /// Lets a render side on this thread draw what is due. A thread does that by itself.
    pub(crate) fn frame(&mut self) {
        if let Place::Here(side) = &mut self.0 {
            side.frame();
        }
    }

    /// Lets a render side on this thread take the input of its backend. False when there was none, or when it has its own
    /// thread, which takes the input by itself.
    pub(crate) fn take_input(&mut self) -> bool {
        match &mut self.0 {
            Place::Here(side) => side.take_input(),
            Place::Thread(_) => false,
        }
    }

    /// Whether a focus of a render side on this thread waits for `move_focus`.
    pub(crate) fn has_new_focus(&self) -> bool {
        matches!(&self.0, Place::Here(side) if side.has_new_focus())
    }

    pub(crate) fn move_focus(&mut self) {
        if let Place::Here(side) = &mut self.0 {
            side.move_focus();
        }
    }

    /// The messages for the generation `generation` of the program since the last call, in order.
    pub(crate) fn take(&mut self, generation: u64) -> Vec<ToProgram> {
        match &mut self.0 {
            Place::Here(side) => side.take(),
            Place::Thread(link) => link.take(generation),
        }
    }

    /// The largest side of a texture the device draws, once its GPU exists (M7-12): on this thread the backend's, on a
    /// thread the one the render thread has told.
    pub(crate) fn texture_limit(&self) -> Option<u32> {
        match &self.0 {
            Place::Here(side) => side.backend().texture_limit(),
            Place::Thread(link) => link.limit,
        }
    }

    /// Asks a question and waits for its answer. Returns the messages that came before it too.
    pub(crate) fn ask(&mut self, generation: u64, question: Question) -> (Vec<ToProgram>, Answer) {
        let mut before = Vec::new();
        self.apply(ToRender::Ask(question));
        let messages = match &mut self.0 {
            Place::Here(side) => side.take(),
            Place::Thread(link) => link.take_answer(generation),
        };
        let mut answer = None;
        for message in messages {
            match message {
                ToProgram::Answer(given) => answer = Some(given),
                other => before.push(other),
            }
        }
        (before, answer.expect("every question has an answer"))
    }
}

/// The tests of the render side look into it: they run on one thread.
#[cfg(test)]
impl<B: SurfaceBackend> std::ops::Deref for Render<B> {
    type Target = RenderSide<B>;

    fn deref(&self) -> &RenderSide<B> {
        match &self.0 {
            Place::Here(side) => side,
            Place::Thread(_) => panic!("the render side is on its own thread"),
        }
    }
}

#[cfg(test)]
impl<B: SurfaceBackend> std::ops::DerefMut for Render<B> {
    fn deref_mut(&mut self) -> &mut RenderSide<B> {
        match &mut self.0 {
            Place::Here(side) => side,
            Place::Thread(_) => panic!("the render side is on its own thread"),
        }
    }
}

impl<B: Display> Render<B> {
    /// Starts a render thread. `connect` runs on it and gives the display, which stays on that thread; its error is
    /// returned. The thread ends when the `Render` is dropped.
    pub fn thread<E: Send + 'static>(
        settings: RenderSettings,
        connect: impl FnOnce() -> Result<B, E> + Send + 'static,
    ) -> Result<Render<B>, E> {
        let (commands, received) = channel::channel();
        let (messages, inbox) = mpsc::channel();
        let (connected, connection) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("render".into())
            .stack_size(STACK)
            .spawn(move || match connect() {
                Ok(display) => {
                    let _ = connected.send(Ok(display.outputs()));
                    run(side(display, &settings), received, Outbox { messages: Some(messages), program: None });
                }
                Err(error) => drop(connected.send(Err(error))),
            })
            .expect("the render thread starts");
        let mut link = Link { commands, inbox, thread: Some(thread), outputs: Outputs::new(), limit: None };
        match connection.recv() {
            Ok(Ok(outputs)) => link.outputs = outputs,
            Ok(Err(error)) => return Err(error),
            Err(_) => link.died(),
        }
        Ok(Render(Place::Thread(link)))
    }
}

/// What the program's thread tells the render thread.
enum Command {
    Render(ToRender),
    /// The loop of the program to wake for messages: each generation has its own.
    Attach(Ping),
    /// Unlocks the session with the proof, and answers with the result; the thread ends after it.
    Unlock(Granted, Sender<Result<(), String>>),
    Stop,
}

/// A message, with the generation of the program that the render side showed when it sent it.
type Stamped = (u64, ToProgram);

/// The program's end of the render thread.
struct Link {
    commands: channel::Sender<Command>,
    inbox: Receiver<Stamped>,
    thread: Option<JoinHandle<()>>,
    /// The outputs of the display, as the program was told last.
    outputs: Outputs,
    /// The largest side of a texture the device draws, as the render thread told it (M7-12).
    limit: Option<u32>,
}

impl Link {
    fn send(&mut self, command: Command) {
        if self.commands.send(command).is_err() {
            self.died();
        }
    }

    fn attach(&mut self, runtime: &mut Runtime<'_>) {
        let (ping, source) = make_ping().expect("the wake of the event loop is created");
        runtime
            .loop_handle()
            .insert_source(source, |(), (), ()| {})
            .expect("the event loop accepts the messages of the render thread");
        self.send(Command::Attach(ping));
        // The outputs are known before `main` runs, so that `shell.bar` finds them (W0007 otherwise).
        runtime.set_outputs(self.outputs.clone());
        runtime.keep_alive();
    }

    /// The unlock on the render thread. A thread that is gone, or that panics, answers with an Err.
    fn unlock(&mut self, granted: Granted) -> Result<(), String> {
        const GONE: &str = "the render thread ended before the unlock";
        let (reply, answer) = mpsc::channel();
        if self.commands.send(Command::Unlock(granted, reply)).is_err() {
            return Err(GONE.into());
        }
        answer.recv().unwrap_or_else(|_| Err(GONE.into()))
    }

    fn take(&mut self, generation: u64) -> Vec<ToProgram> {
        let mut out = Vec::new();
        loop {
            match self.inbox.try_recv() {
                Ok(message) => self.keep(generation, message, &mut out),
                Err(mpsc::TryRecvError::Empty) => return out,
                Err(mpsc::TryRecvError::Disconnected) => self.died(),
            }
        }
    }

    /// The messages up to the next answer, which is the last one.
    fn take_answer(&mut self, generation: u64) -> Vec<ToProgram> {
        let mut out = Vec::new();
        while !matches!(out.last(), Some(ToProgram::Answer(_))) {
            match self.inbox.recv() {
                Ok(message) => self.keep(generation, message, &mut out),
                Err(_) => self.died(),
            }
        }
        out
    }

    /// Adds a message to `out`, unless it is about the bars and nodes of an older generation.
    fn keep(&mut self, generation: u64, (of, message): Stamped, out: &mut Vec<ToProgram>) {
        if let ToProgram::Outputs(outputs) = &message {
            self.outputs.clone_from(outputs);
        }
        if let ToProgram::TextureLimit(limit) = &message {
            self.limit = Some(*limit);
        }
        if of == generation || message.outlives_generation() {
            out.push(message);
        }
    }

    /// The render thread is gone without being told to stop: it panicked, which is a defect of Kachel. The program ends with
    /// that panic, instead of going on without a display.
    fn died(&mut self) -> ! {
        match self.thread.take().map(JoinHandle::join) {
            Some(Err(panic)) => resume_unwind(panic),
            _ => panic!("the render thread ended before the program"),
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            // A panic of the render thread was printed; the program is ending already.
            let _ = thread.join();
        }
    }
}

/// The render thread's end: the messages, and the loop of the program to wake for them.
struct Outbox {
    messages: Option<Sender<Stamped>>,
    program: Option<Ping>,
}

impl Outbox {
    fn send(&self, generation: u64, messages: Vec<ToProgram>) {
        if messages.is_empty() {
            return;
        }
        if let Some(to) = &self.messages {
            for message in messages {
                let _ = to.send((generation, message));
            }
        }
        self.wake();
    }

    fn wake(&self) {
        if let Some(program) = &self.program {
            program.ping();
        }
    }
}

impl Drop for Outbox {
    /// The program is woken when the thread ends, also by a panic, and finds the messages closed.
    fn drop(&mut self) {
        self.messages = None;
        self.wake();
    }
}

/// The loop of the render thread: it waits for the display and for the program, and draws what either changed.
fn run<B: Display>(mut side: RenderSide<B>, commands: channel::Channel<Command>, mut out: Outbox) {
    let mut events: EventLoop<'_, VecDeque<Command>> = EventLoop::try_new().expect("the event loop starts");
    let connection: OwnedFd = side.backend().connection();
    events
        .handle()
        .insert_source(Generic::new(connection, Interest::READ, Mode::Level), |_, _, _| Ok(PostAction::Continue))
        .expect("the event loop accepts the display");
    events
        .handle()
        .insert_source(commands, |event, (), waiting: &mut VecDeque<Command>| {
            waiting.push_back(match event {
                channel::Event::Msg(command) => command,
                channel::Event::Closed => Command::Stop,
            });
        })
        .expect("the event loop accepts the program");
    let mut waiting = VecDeque::new();
    loop {
        while let Some(command) = waiting.pop_front() {
            match command {
                Command::Render(message) => {
                    // An answer comes from the state that everything before the question has led to.
                    if matches!(message, ToRender::Ask(_)) {
                        draw(&mut side);
                    }
                    side.apply(message);
                }
                Command::Attach(program) => {
                    out.program = Some(program);
                    // What was sent while no loop listened is waiting.
                    out.wake();
                }
                Command::Unlock(granted, reply) => {
                    // The display goes to the unlock, and this thread ends with it (ADR 0117).
                    let result = side.into_backend().unlock(granted);
                    let _ = reply.send(result);
                    return;
                }
                Command::Stop => return,
            }
        }
        // Once in each turn, not in `draw`: with a frame slower than the repeat, `draw` would not end while a key is held. The
        // display is read first, so that a key released meanwhile does not repeat.
        side.pump();
        side.woke();
        draw(&mut side);
        out.send(side.generation(), side.take());
        // A held key repeats without the display sending anything: the loop wakes for the next repeat (#251).
        let timeout = side.backend().wake().map(|at| at.saturating_duration_since(std::time::Instant::now()));
        events.dispatch(timeout, &mut waiting).expect("the event loop dispatches");
    }
}

/// Takes the input of the display and draws what is due, until the display has nothing more: a present may read events of
/// the connection, which then no longer wake the loop.
fn draw<B: Display>(side: &mut RenderSide<B>) {
    loop {
        side.pump();
        let input = side.take_input();
        side.move_focus();
        side.frame();
        if !input {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{pipe, PipeReader, PipeWriter};
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    use kachel_lock::Granted;
    use kachel_render::{DrawList, FontSystem, RenderError};

    use super::*;
    use crate::backend::{BackendEvent, Headless, SurfaceDesc, SurfaceId};

    /// A display without outputs. `ended` is set when it is dropped; `broken` makes the next `pump` panic; `unlocks` counts
    /// the calls of `unlock`.
    struct Fake {
        inner: Headless,
        connection: (PipeReader, PipeWriter),
        ended: Arc<AtomicBool>,
        broken: Arc<AtomicBool>,
        unlocks: Arc<AtomicUsize>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.ended.store(true, Ordering::SeqCst);
        }
    }

    impl SurfaceBackend for Fake {
        fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
            self.inner.open(desc)
        }

        fn close(&mut self, id: SurfaceId) {
            self.inner.close(id);
        }

        fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
            self.inner.ready(id)
        }

        fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
            self.inner.present(id, list, fonts)
        }

        fn take_events(&mut self) -> Vec<BackendEvent> {
            Vec::new()
        }

        fn unlock(self, _granted: Granted) -> Result<(), String> {
            self.unlocks.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    impl Display for Fake {
        fn outputs(&self) -> Outputs {
            Outputs::new()
        }

        fn connection(&self) -> OwnedFd {
            self.connection.0.try_clone().expect("a descriptor").into()
        }

        fn pump(&mut self) {
            assert!(!self.broken.load(Ordering::SeqCst), "the display broke");
        }
    }

    fn start(ended: &Arc<AtomicBool>, broken: &Arc<AtomicBool>) -> Render<Fake> {
        start_counting(ended, broken, &Arc::default())
    }

    fn start_counting(ended: &Arc<AtomicBool>, broken: &Arc<AtomicBool>, unlocks: &Arc<AtomicUsize>) -> Render<Fake> {
        let (ended, broken, unlocks) = (Arc::clone(ended), Arc::clone(broken), Arc::clone(unlocks));
        let connect = move || {
            Ok::<_, String>(Fake {
                inner: Headless::default(),
                connection: pipe().expect("a pipe"),
                ended,
                broken,
                unlocks,
            })
        };
        Render::thread(RenderSettings::default(), connect).expect("the display is there")
    }

    /// The proof of a successful check, made by the fake checker of `kachel_lock`.
    fn granted() -> kachel_lock::Granted {
        let mut checker = kachel_lock::Checker::fake("hunter22", || {});
        checker.check("hunter22".to_string()).expect("a check");
        checker.try_answer().expect("an answer").expect("granted")
    }

    /// The unlock over the render thread reaches the backend once, and the display is gone when it returns.
    #[test]
    fn an_unlock_over_the_thread_reaches_the_backend_once() {
        let (ended, broken, unlocks) = (Arc::default(), Arc::default(), Arc::default());
        let render = start_counting(&ended, &broken, &unlocks);
        assert_eq!(render.unlock(granted()), Ok(()));
        assert_eq!(unlocks.load(Ordering::SeqCst), 1, "the backend unlocks once");
        assert!(ended.load(Ordering::SeqCst), "the display is gone when the unlock returns");
    }

    /// Dropping the render side without an unlock never unlocks: the display is only dropped.
    #[test]
    fn dropping_the_render_side_does_not_unlock() {
        let (ended, broken, unlocks) = (Arc::default(), Arc::default(), Arc::default());
        drop(start_counting(&ended, &broken, &unlocks));
        assert_eq!(unlocks.load(Ordering::SeqCst), 0, "no unlock");
        assert!(ended.load(Ordering::SeqCst));
    }

    #[test]
    fn dropping_the_render_side_ends_its_thread_and_frees_the_display_first() {
        let (ended, broken) = (Arc::default(), Arc::default());
        let mut render = start(&ended, &broken);
        let (before, answer) = render.ask(0, Question::Moving);
        assert!(before.is_empty() && matches!(answer, Answer::Yes(false)), "the thread answers");
        assert!(!ended.load(Ordering::SeqCst), "the display lives with the thread");
        drop(render);
        assert!(ended.load(Ordering::SeqCst), "the display is gone when the drop returns");
    }

    #[test]
    fn a_display_that_cannot_be_connected_gives_its_error() {
        let connect = || Err::<Fake, _>("no display".to_string());
        assert_eq!(Render::thread(RenderSettings::default(), connect).err().as_deref(), Some("no display"));
    }

    #[test]
    fn a_panic_of_the_render_thread_ends_the_program_with_it() {
        let (ended, broken) = (Arc::default(), Arc::default());
        let mut render = start(&ended, &broken);
        broken.store(true, Ordering::SeqCst);
        let panic = catch_unwind(AssertUnwindSafe(|| render.ask(0, Question::Moving))).err().expect("the ask panics");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"the display broke"), "it is the panic of the thread");
    }
}
