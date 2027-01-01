//! The processes of `kachel/system` (ADR 0121, #346): the list that `/proc/PID` gives, the share of the machine's time that each
//! process took since the last sample, and the signals of the two actions. A process is named by its number and its start
//! (field 22 of `stat`), so a reused number is never hit. Kernel threads (an empty command line) and zombies are left out of
//! the list. Each file of a sample is read once, into one buffer that the sample reuses.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::Path;

use super::reading::read_counters;

/// The longest command that the list shows, in characters; a longer one is cut.
pub const COMMAND_MAX: usize = 300;

/// A process of the list: its number and start (its identity), its name, command and user, its share of the machine's time
/// since the last sample (0.0 to 1.0, 1.0 is every core busy), and its resident memory in bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct Process {
    pub pid: i64,
    pub start: i64,
    pub name: String,
    pub command: String,
    pub user: String,
    pub cpu: f64,
    pub memory: i64,
}

/// One process of a sample before its share is known: the ticks of its user and system time, as the kernel counts them.
#[derive(Debug, Clone, PartialEq)]
pub struct Raw {
    pub pid: i64,
    pub start: i64,
    pub ticks: u64,
    pub name: String,
    pub command: String,
    pub user: String,
    pub memory: i64,
}

/// A sample of `/proc`: the ticks of the whole machine (every processor), and the processes that were read, by number.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub machine: u64,
    pub processes: Vec<Raw>,
}

/// The ticks of the previous sample: the machine's total, and the ticks of each process by number and start.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Earlier {
    pub machine: u64,
    pub ticks: BTreeMap<(i64, i64), u64>,
}

/// The fields of one `stat` line that the list needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Stat {
    pub comm: String,
    pub state: char,
    pub ticks: u64,
    pub start: i64,
}

/// Parses one `/proc/PID/stat` line. The name is taken from the first `(` to the last `)`, so a name with spaces or brackets
/// is read whole. None when a field is missing or not a number.
pub fn parse_stat(text: &str) -> Option<Stat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let comm = text[open + 1..close].to_string();
    // `rest[n - 3]` is field `n` of the line (field 3 is the state).
    let rest: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let state = rest.first()?.chars().next()?;
    let utime: u64 = rest.get(11)?.parse().ok()?;
    let stime: u64 = rest.get(12)?.parse().ok()?;
    let start: i64 = rest.get(19)?.parse().ok()?;
    Some(Stat { comm, state, ticks: utime.saturating_add(stime), start })
}

/// The user id of a `/proc/PID/status` text (the first number of its `Uid:` line).
pub fn uid_of(status: &str) -> Option<u32> {
    let line = status.lines().find_map(|l| l.strip_prefix("Uid:"))?;
    line.split_whitespace().next()?.parse().ok()
}

/// The name of user `uid` in a `/etc/passwd` text, or the number when the file has no such user.
pub fn user_name(passwd: &str, uid: u32) -> String {
    for line in passwd.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.get(2).and_then(|u| u.parse::<u32>().ok()) == Some(uid) {
            if let Some(name) = fields.first().filter(|n| !n.is_empty()) {
                return name.to_string();
            }
        }
    }
    uid.to_string()
}

/// The command of a command line (its arguments are NUL-separated): the arguments joined with spaces, control characters
/// replaced by `?`, and cut at `COMMAND_MAX` characters. Also returns the file name of the first argument. Both are empty
/// for an empty command line, which is a kernel thread.
pub fn command_of(cmdline: &[u8]) -> (String, String) {
    let trimmed = cmdline.strip_suffix(&[0u8]).unwrap_or(cmdline);
    let args: Vec<String> = trimmed.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let first = args.first().and_then(|a| a.rsplit('/').next()).unwrap_or("").to_string();
    let joined = args.join(" ");
    let command: String = joined.chars().take(COMMAND_MAX).map(|c| if c.is_control() { '?' } else { c }).collect();
    (command, first)
}

/// The name of a process: its `comm`, or the file name of its first argument when `comm` is cut off at 15 characters.
pub fn name_of(comm: &str, first_arg: &str) -> String {
    let file = first_arg.rsplit('/').next().unwrap_or("");
    if comm.chars().count() == 15 && !file.is_empty() {
        file.to_string()
    } else {
        comm.to_string()
    }
}

/// The processes with their share: the ticks that a process took since `earlier`, over the ticks of the whole machine since
/// then (1.0 is every core busy). A process that is new, or a machine that did not move, has 0.0. Returns the list (in the
/// order of the snapshot) and the ticks to keep for the next sample.
pub fn with_shares(snapshot: &Snapshot, earlier: Option<&Earlier>) -> (Vec<Process>, Earlier) {
    let machine = earlier.map_or(0, |e| snapshot.machine.saturating_sub(e.machine));
    let mut ticks = BTreeMap::new();
    let mut list = Vec::with_capacity(snapshot.processes.len());
    for raw in &snapshot.processes {
        let key = (raw.pid, raw.start);
        ticks.insert(key, raw.ticks);
        let cpu = match earlier.and_then(|e| e.ticks.get(&key)) {
            Some(before) if machine > 0 => (raw.ticks.saturating_sub(*before) as f64 / machine as f64).clamp(0.0, 1.0),
            _ => 0.0,
        };
        list.push(Process {
            pid: raw.pid,
            start: raw.start,
            name: raw.name.clone(),
            command: raw.command.clone(),
            user: raw.user.clone(),
            cpu,
            memory: raw.memory,
        });
    }
    (list, Earlier { machine: snapshot.machine, ticks })
}

/// The page size in bytes (the unit of the resident pages in `statm`).
fn page_size() -> i64 {
    // SAFETY: sysconf with a constant name has no preconditions.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if size > 0 {
        size as i64
    } else {
        4096
    }
}

/// Reads one file into `buf` (cleared first); None when it cannot be read (a process that ended).
fn read_into<'a>(path: &Path, buf: &'a mut Vec<u8>) -> Option<&'a [u8]> {
    buf.clear();
    fs::File::open(path).ok()?.read_to_end(buf).ok()?;
    Some(buf.as_slice())
}

/// One process of `dir/PID`, or None when it is a kernel thread, a zombie, or it ended while it was read.
fn read_process(dir: &Path, pid: i64, names: &mut Cache, buf: &mut Vec<u8>) -> Option<Raw> {
    let base = dir.join(pid.to_string());
    let stat_text = String::from_utf8_lossy(read_into(&base.join("stat"), buf)?).into_owned();
    let stat = parse_stat(&stat_text)?;
    if stat.state == 'Z' || stat.state == 'X' {
        return None;
    }
    let statm = String::from_utf8_lossy(read_into(&base.join("statm"), buf)?).into_owned();
    let resident: i64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    let status = String::from_utf8_lossy(read_into(&base.join("status"), buf)?).into_owned();
    let uid = uid_of(&status)?;
    let (command, first) = {
        let bytes = read_into(&base.join("cmdline"), buf)?;
        if bytes.is_empty() {
            return None;
        }
        command_of(bytes)
    };
    Some(Raw {
        pid,
        start: stat.start,
        ticks: stat.ticks,
        name: name_of(&stat.comm, &first),
        command,
        user: names.user(uid),
        memory: resident.saturating_mul(page_size()),
    })
}

/// The user names of a sample: `/etc/passwd` is read once per sample, and each user id is looked up once.
struct Cache {
    passwd: String,
    users: HashMap<u32, String>,
}

impl Cache {
    fn new() -> Cache {
        Cache { passwd: fs::read_to_string("/etc/passwd").unwrap_or_default(), users: HashMap::new() }
    }

    fn user(&mut self, uid: u32) -> String {
        let passwd = &self.passwd;
        self.users.entry(uid).or_insert_with(|| user_name(passwd, uid)).clone()
    }
}

/// A sample of the processes of `dir` (`/proc`, or a stand-in directory): the machine's ticks from its `stat`, and every
/// process directory that is a process of the list, sorted by number. None when the machine's `stat` cannot be read.
pub fn read_snapshot(dir: &Path, buf: &mut Vec<u8>) -> Option<Snapshot> {
    let machine = read_counters(dir)?.all.total;
    let mut names = Cache::new();
    let mut processes = Vec::new();
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<i64>().ok())
        else {
            continue;
        };
        if let Some(raw) = read_process(dir, pid, &mut names, buf) {
            processes.push(raw);
        }
    }
    processes.sort_by_key(|p| p.pid);
    Some(Snapshot { machine, processes })
}

/// The answer of a signal: sent, or the reason it was not. `code` is the number of the `Kind` of `kachel/system` (0 is sent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signalled {
    Sent,
    Gone,
    NotAllowed,
    Refused(String),
}

impl Signalled {
    /// 0 sent, 1 `Gone`, 2 `NotAllowed`, 3 `Refused`.
    pub fn code(&self) -> i64 {
        match self {
            Signalled::Sent => 0,
            Signalled::Gone => 1,
            Signalled::NotAllowed => 2,
            Signalled::Refused(_) => 3,
        }
    }

    /// The text of a refusal, empty when the signal was sent (the package words the other kinds itself).
    pub fn text(&self) -> String {
        match self {
            Signalled::Refused(text) => text.clone(),
            _ => String::new(),
        }
    }
}

/// The refusals that need no look at the process: pid 1 and below, and the own process of the shell (Kachel).
pub fn guard(pid: i64) -> Option<Signalled> {
    if pid <= 1 || pid == i64::from(std::process::id()) {
        Some(Signalled::NotAllowed)
    } else {
        None
    }
}

/// The answer of a failed system call, from the last OS error.
fn failed() -> Signalled {
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => Signalled::Gone,
        Some(libc::EPERM) | Some(libc::EACCES) => Signalled::NotAllowed,
        _ => Signalled::Refused(format!("the signal was refused: {}", std::io::Error::last_os_error())),
    }
}

/// Sends SIGTERM (`force` false) or SIGKILL to the process `pid` with the start `start`, reading `dir` (`/proc`). The process is
/// identified by a pidfd that is opened first; only then is its start read and compared, so a number that was reused in the
/// meantime is `Gone`. A zombie is `Gone`. Ok is returned when the signal was sent; that the process is gone shows the list.
pub fn send(dir: &Path, pid: i64, start: i64, force: bool) -> Signalled {
    if let Some(answer) = guard(pid) {
        return answer;
    }
    let Ok(raw_pid) = i32::try_from(pid) else {
        return Signalled::Gone;
    };
    // SAFETY: pidfd_open takes a pid and a flags word; the returned descriptor is owned by `fd` from here on.
    let raw_fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw_pid, 0) };
    if raw_fd < 0 {
        return failed();
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd as i32) };
    let current = fs::read_to_string(dir.join(pid.to_string()).join("stat")).ok().and_then(|t| parse_stat(&t));
    match current {
        Some(stat) if stat.start == start && stat.state != 'Z' && stat.state != 'X' => {}
        _ => return Signalled::Gone,
    }
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: the descriptor is a live pidfd, and a null siginfo with flags 0 is the plain kill of the pidfd.
    let sent = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            std::os::fd::AsRawFd::as_raw_fd(&fd),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if sent == 0 {
        Signalled::Sent
    } else {
        failed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command};
    use std::time::Duration;

    /// A line of `/proc/PID/stat` with the given name, state, ticks (utime, stime) and start.
    fn stat_line(name: &str, state: char, utime: u64, stime: u64, start: i64) -> String {
        format!("42 ({name}) {state} 1 42 42 0 -1 4194560 100 0 0 0 {utime} {stime} 0 0 20 0 1 0 {start} 0 0\n")
    }

    #[test]
    fn the_name_runs_from_the_first_bracket_to_the_last_one() {
        let stat = parse_stat(&stat_line("(a) b)", 'S', 7, 3, 901)).expect("a stat line");
        assert_eq!(
            stat.comm, "(a) b)",
            "the line wraps the name in brackets: the name is what lies between the first and the last one"
        );
        assert_eq!(stat.state, 'S');
        assert_eq!(stat.ticks, 10, "user and system time");
        assert_eq!(stat.start, 901, "field 22");
    }

    #[test]
    fn a_broken_stat_line_is_none() {
        assert_eq!(parse_stat("42 (x) S 1"), None, "too few fields");
        assert_eq!(parse_stat("42 x S"), None, "no brackets");
    }

    #[test]
    fn the_user_is_the_name_or_the_number() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\ntobias:x:1000:1000::/home/tobias:/bin/zsh\n";
        assert_eq!(user_name(passwd, 1000), "tobias");
        assert_eq!(user_name(passwd, 4242), "4242", "an unknown user is the number");
        assert_eq!(uid_of("Name:\tfoo\nUid:\t1000\t1000\t1000\t1000\n"), Some(1000));
    }

    #[test]
    fn the_command_has_spaces_and_no_control_characters() {
        let (command, first) = command_of(b"/usr/bin/sleep\x0030\x00");
        assert_eq!(command, "/usr/bin/sleep 30");
        assert_eq!(first, "sleep");
        let (tab, _) = command_of(b"prog\x00a\tb\x00");
        assert_eq!(tab, "prog a?b", "a control character is replaced by ?");
    }

    #[test]
    fn a_long_command_is_cut_on_a_character_boundary() {
        let long = format!("x{}", "é".repeat(400));
        let (command, _) = command_of(long.as_bytes());
        assert_eq!(command.chars().count(), COMMAND_MAX);
        assert!(command.starts_with("xé"));
    }

    #[test]
    fn an_empty_command_line_is_a_kernel_thread() {
        assert_eq!(command_of(b""), (String::new(), String::new()));
    }

    #[test]
    fn a_cut_comm_takes_the_file_name_of_the_first_argument() {
        assert_eq!(name_of("fifteen-chars-x", "/usr/bin/fifteen-chars-xyz"), "fifteen-chars-xyz");
        assert_eq!(name_of("short", "/usr/bin/other"), "short", "comm is kept when it is not cut off");
        assert_eq!(name_of("fifteen-chars-x", ""), "fifteen-chars-x", "no argument, no change");
    }

    #[test]
    fn the_share_is_the_process_ticks_over_the_machine_ticks() {
        let raw = |pid: i64, ticks: u64| Raw {
            pid,
            start: 7,
            ticks,
            name: "p".into(),
            command: "p".into(),
            user: "u".into(),
            memory: 1,
        };
        let first = Snapshot { machine: 1000, processes: vec![raw(2, 100)] };
        let (list, earlier) = with_shares(&first, None);
        assert_eq!(list[0].cpu, 0.0, "the first sample has no share");
        let second = Snapshot { machine: 1400, processes: vec![raw(2, 300)] };
        let (list, _) = with_shares(&second, Some(&earlier));
        assert_eq!(list[0].cpu, 0.5, "200 of 400 machine ticks");
        let third = Snapshot { machine: 1400, processes: vec![raw(2, 400)] };
        let (list, _) = with_shares(&third, Some(&Earlier { machine: 1400, ticks: [((2, 7), 300)].into() }));
        assert_eq!(list[0].cpu, 0.0, "a machine that did not move gives no share");
    }

    #[test]
    fn a_stand_in_directory_gives_its_processes_sorted_and_leaves_out_threads_and_zombies() {
        let dir = std::env::temp_dir().join(format!("kachel-processes-{}-stand_in", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("the stand-in");
        fs::write(dir.join("stat"), "cpu 1 0 1 8 0 0 0 0\n").expect("stat");
        let status = "Name:\tx\nUid:\t0\t0\t0\t0\n";
        for (pid, state, cmdline) in [
            ("30", 'S', &b"/bin/tool\0-x\0"[..]),
            ("10", 'S', &b"sleep\x0030\x00"[..]),
            ("20", 'Z', &b""[..]),
            ("40", 'S', &b""[..]),
        ] {
            let base = dir.join(pid);
            fs::create_dir_all(&base).expect("a process");
            fs::write(base.join("stat"), stat_line("sleep", state, 5, 5, 900)).expect("stat");
            fs::write(base.join("statm"), "100 25 0 0 0 0 0\n").expect("statm");
            fs::write(base.join("status"), status).expect("status");
            fs::write(base.join("cmdline"), cmdline).expect("cmdline");
        }
        fs::write(dir.join("version"), "not a process").expect("a file");
        let mut buf = Vec::new();
        let snapshot = read_snapshot(&dir, &mut buf).expect("a snapshot");
        let pids: Vec<i64> = snapshot.processes.iter().map(|p| p.pid).collect();
        assert_eq!(pids, vec![10, 30], "sorted; the zombie 20 and the kernel thread 40 are left out");
        assert_eq!(snapshot.processes[0].memory, 25 * page_size());
        assert_eq!(snapshot.processes[0].command, "sleep 30");
        assert_eq!(snapshot.processes[0].name, "sleep");
        let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
        assert_eq!(snapshot.processes[0].user, user_name(&passwd, 0), "the user is looked up in /etc/passwd");
        assert_eq!(snapshot.machine, 1 + 1 + 8);
        let _ = fs::remove_dir_all(&dir);
    }

    /// A child that the test started: the signal goes only to it.
    fn child() -> Child {
        Command::new("sleep").arg("30").spawn().expect("sleep")
    }

    fn start_of(pid: u32) -> i64 {
        let text = fs::read_to_string(format!("/proc/{pid}/stat")).expect("the child's stat");
        parse_stat(&text).expect("a stat line").start
    }

    #[test]
    fn a_signal_with_the_right_start_ends_the_child() {
        let mut child = child();
        let pid = child.id() as i64;
        let start = start_of(child.id());
        assert_eq!(send(Path::new("/proc"), pid, start, false), Signalled::Sent);
        let status = child.wait().expect("the child ends");
        assert!(!status.success(), "SIGTERM ended it");
    }

    #[test]
    fn a_start_that_differs_is_gone_and_the_child_lives_on() {
        let mut child = child();
        let pid = child.id() as i64;
        let start = start_of(child.id());
        assert_eq!(send(Path::new("/proc"), pid, start + 1, true), Signalled::Gone, "a reused number is not hit");
        std::thread::sleep(Duration::from_millis(50));
        assert!(child.try_wait().expect("a status").is_none(), "the child still runs");
        assert_eq!(send(Path::new("/proc"), pid, start, true), Signalled::Sent);
        child.wait().expect("the child ends");
    }

    #[test]
    fn a_zombie_is_gone_and_pid_one_is_not_allowed_without_a_signal() {
        let mut child = child();
        let pid = child.id() as i64;
        let start = start_of(child.id());
        let _ = unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            send(Path::new("/proc"), pid, start, false),
            Signalled::Gone,
            "an ended child that is not reaped is a zombie"
        );
        child.wait().expect("reaped");
        assert_eq!(send(Path::new("/proc"), 1, 0, true), Signalled::NotAllowed);
        assert_eq!(send(Path::new("/proc"), 0, 0, true), Signalled::NotAllowed);
        assert_eq!(
            send(Path::new("/proc"), i64::from(std::process::id()), 0, true),
            Signalled::NotAllowed,
            "the own process"
        );
    }

    /// The CPU time of this process so far, in seconds (user and system).
    fn process_cpu() -> f64 {
        // SAFETY: getrusage fills the struct it is given; an all-zero rusage is a valid starting value.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        secs(usage.ru_utime) + secs(usage.ru_stime)
    }

    /// The cost of the list (ADR 0121, #346): 30 s of reads of `/proc` at an interval of 1 s and of 3 s, with the shares worked out
    /// at each read, and the CPU time of this process. Run by hand: `cargo test -p kachel-ir measure_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_cost() {
        for every_ms in [1000u64, 3000] {
            let mut buf = Vec::new();
            let cpu0 = process_cpu();
            let started = std::time::Instant::now();
            let mut reads = 0;
            let mut listed = 0;
            let mut earlier = None;
            while started.elapsed() < Duration::from_secs(30) {
                let snapshot = read_snapshot(Path::new("/proc"), &mut buf).expect("a snapshot");
                let (list, next) = with_shares(&snapshot, earlier.as_ref());
                earlier = Some(next);
                listed = list.len();
                reads += 1;
                std::thread::sleep(Duration::from_millis(every_ms));
            }
            let cpu = process_cpu() - cpu0;
            println!(
                "interval {every_ms} ms: {reads} reads of {listed} processes in {:.1} s, CPU time {cpu:.3} s",
                started.elapsed().as_secs_f64()
            );
        }
    }
}
