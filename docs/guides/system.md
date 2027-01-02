# System load (`kachel/system`)

`kachel/system` tells the load of the processor, whole and per core, and the memory and swap (ADR 0121, #344). It also tells the graphics
cards, the temperatures, the fans, the traffic of the network adapters and the space of the disks (#345). Each is a source: a reader
gets a value at the interval it asks for. The processes (#346) have their own source and two actions, described below.

```kachel check
import "kachel/shell"
import "kachel/system"
import "std/option"

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 32px}, Bar {})
end

component Bar()
  derived load = option.unwrap_or(option.map(system.cpu(1s), fn(c) c.load end), 0.0)
  derived disks = system.disks(5s)
  Text { text = "CPU {load} disks {len(disks)}" }
end
```

## The sources

- **The processor is `cpu(every)`**: `Cpu` with `load` (the busy share of the time since the last sample, from 0.0 to 1.0) and `cores`
  (the same for each online core, in the kernel's order). It is `None` until two samples exist.
- **The memory is `memory(every)`**: `Memory` with `total`, `used`, `available`, `swap_total` and `swap_used` in bytes. `used` is the total
  less the available memory, as the kernel counts it.
- **The graphics cards are `graphics(every)`**: a list of `Graphics`, each with `name`, `driver` (`amdgpu`, `i915`, ...), `load` (0.0 to 1.0),
  and `memory_total` and `memory_used` in bytes. What the driver does not tell is `None`, not 0.
- **The temperatures are `temperatures(every)`**: a list of `Temperature`, each with `name`, `part`, `celsius`, `high` and `critical`.
- **The fans are `fans(every)`**: a list of `Fan`, each with `name`, `part` and `rpm`.
- **The traffic is `traffic(every)`**: a list of `Traffic`, each with `adapter` and the rates `received` and `sent` in bytes per second.
- **The disks are `disks(every)`**: a list of `Disk`, each with `path` (the mount point), `device`, `kind` (the file system's type), and the
  space in bytes: `total`, `used` and `available`.
- **The processes are `processes(every)`**: see "The processes" below.

## What a value means

- **Readers share a measurement.** Readers with the same kind and interval read the same samples; another interval has its own, so each
  load is over the time of its own interval. A time under 100 ms counts as 100 ms.
- **Nothing is measured without a reader.** The package starts its measurement at the first reader and ends it with the last one. A program
  that shows no value does not read the files at all.
- **The first values take a moment.** The processor needs two samples: the second comes after the interval or a quarter of a second,
  whichever is shorter. The traffic needs two samples too: an adapter that is new has no rate until the next sample, and an adapter that
  is gone leaves the list. The other values come with their first sample.
- **An empty list is nothing to show.** A list is empty when the files are missing or broken, and for a kind that the machine does not have.
- **A card that sleeps is not woken.** A graphics card whose `power/runtime_status` is `suspended` has no load and no memory while it sleeps, and its
  temperatures and fans are not in the lists. An awake card may stay awake while it is read: read it in a panel that is open, not all the time.
- **Intel cards have no load here.** A normal user can read no whole-card load of an Intel GPU (the busy counter is not in sysfs, and the
  perf counters need a privilege), so an Intel card has `load` and its memory as `None`. NVIDIA's own driver is not asked either.
- **Names a user reads.** A processor sensor is `Processor`, a graphics card's sensors are `Graphics`, `Graphics hot spot` and
  `Graphics memory`, an SSD is `SSD`; any other sensor has its label, else its driver's name. The graphics card's name is its device name
  from `pci.ids` when that file is there, else `AMD graphics`, `Intel graphics` or `NVIDIA graphics`, with the card's number when there are
  two. Two of one name get a number each.
- **Values that cannot be true are left out.** A temperature below -50 or above 200 degrees, and exactly 0 degrees, is not in the list.
- **The disks are the real file systems.** A device under `/dev/`, a zfs or btrfs pool, and a network file system (nfs, cifs) are disks. A
  device that is mounted twice is one disk, at its shortest path. `tmpfs`, overlays, images (squashfs) and `/nix/store` are not
  disks.
- **A disk that hangs blocks nothing.** Each `statvfs` runs on a worker of its own; the answers of one reading wait at most one second in all.
  A disk whose call still hangs is left out of the list and is not asked again until that call ends.
- **None or an empty list means nothing to show.** When a file is missing or broken, the value is `None` or the list is empty, with no message.
- **A headless run shows none.** Without `--fake system=FILE` every value is `None` and every list is empty.

## The processes

`processes(every)` is a list of `Process`, ordered by number: `id`, `name`, `command` (the command line, cut at 300 characters), `user`,
`cpu` and `memory` (the resident size in bytes). Sorting and searching are program code:

```kachel check
import "kachel/shell"
import "kachel/system"
import "std/array"
import "std/fuzzy"

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 200px}, Processes {})
end

component Processes()
  state query = ""
  state told = ""
  state stopped: Option[system.ProcessId] = None
  derived found = fuzzy.search(system.processes(2s), query, fn(p) [p.name, p.command] end)
  derived busiest = array.take(array.sort_by(found, fn(a, b) a.item.cpu > b.item.cpu end), 10)
  Column {
    TextField { text = query, on_change = fn(text) query = text end },
    for m in busiest key m.item.id.pid do
      Text {
        text = "{m.item.name} {if stopped == Some(m.item.id) then "force" else "stop" end}",
        on_click = fn()
          if stopped == Some(m.item.id) then
            system.force(m.item.id, fn(r) told = answer(r) end)
          else
            stopped = Some(m.item.id)
            system.stop(m.item.id, fn(r) told = answer(r) end)
          end
        end,
      }
    end,
    Text { text = told },
  }
end

fn answer(r: Result[(), system.Problem]): string
  match r
    Ok(_) => "the signal was sent"
    Err(problem) => problem.text
  end
end
```

- **`cpu` is a share of the whole machine**, from 0.0 to 1.0, since the last sample: 1.0 is every core busy. One busy core of eight is
  0.125. The first sample has 0.0 for each process.
- **The list costs more than the other sources**: each sample reads four small files of each process. A time under 500 ms counts as 500 ms;
  read the list only while it is shown. Kernel threads and ended processes that wait for their parent are not in it.
- **A process is its number and its start** (`ProcessId`). The system uses a number again; an action on an `id` whose process has ended never
  hits the new one, it says `Gone`.
- **First `stop`, then `force`.** `stop` asks the process to end (SIGTERM), so it can save its work. `force` ends it (SIGKILL). `Ok` means that
  the signal was sent: that the process is gone shows the list. Offer `force` when it is still there.
- **A problem has a `kind`**: `Gone`, `NotAllowed` (a process of another user, process 1, or the program itself) or `Refused`, and a `text`.
- **A command line may hold a secret** that its program got as an argument. The package writes it to no log; show it only where the user
  asks for it.
- **A headless run ends no process.** With a fake the signal is logged and the process leaves the fake's list; without one it is `Refused`.

## The fake

`--fake system=FILE` gives the values of a run. The file has the processor (`cpu`) and the memory (`memory`), and the lists `graphics`,
`temperatures`, `fans`, `traffic` and `disks` with the field names above (`load` of a card may be null), and `processes`, each with `pid`,
`start`, `name`, `command`, `user`, `cpu` and `memory`: a `stubborn` one stays after `stop`, a `protected` one is `NotAllowed`. The accepted
signals are in `--fake-log` and in `fake.log service=system`. Its `events` are a script: each
has `after_ms` and the values it replaces, and `null` clears one of them. The readers see the values at their own interval, under the
fake clock. The file is checked as a whole when it is read: an error is E0513.

```json
{"cpu": {"load": 0.35, "cores": [0.4, 0.3]},
 "memory": {"total": 16000000000, "used": 4000000000, "available": 12000000000, "swap_total": 0, "swap_used": 0},
 "processes": [
  {"pid": 101, "start": 5000, "name": "firefox", "command": "firefox --new-window", "user": "alice", "cpu": 0.21, "memory": 900000000}],
 "events": [{"after_ms": 3000, "cpu": {"load": 0.9, "cores": [0.9, 0.9]}}]}
```

## The real files

The real reading reads `/proc/PID` (`stat`, `statm`, `status`, `cmdline`), `/etc/passwd`, `/proc/stat`, `/proc/meminfo`, `/proc/net/dev` and `/proc/self/mountinfo`, and `/sys/class/drm` and
`/sys/class/hwmon`. `KACHEL_PROC_DIR` and `KACHEL_SYS_DIR` name stand-in directories for the tests and for agents.

## The cost

A reader at one second costs little. The measurement of a release build is in ADR 0121, "Built (#345)".

## What is not checked on real hardware

The tests read stand-in files. Not checked on real hardware: the load and the memory of a real graphics card (AMD and Intel, two cards, and
one that sleeps), the fans and temperatures of a real board, and a network disk that does not answer.
