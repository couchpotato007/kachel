# System load (`kachel/system`)

`kachel/system` tells the load of the processor, whole and per core, and the memory and swap (ADR 0121, #344). It has two sources,
`cpu(every)` and `memory(every)`: a reader gets a value at the interval it asks for. Nothing is set, so the package has no actions.

```kachel check
import "kachel/shell"
import "kachel/system"
import "std/option"

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 32px}, Bar {})
end

component Bar()
  derived load = option.unwrap_or(option.map(system.cpu(1s), fn(c) c.load end), 0.0)
  Text { text = "CPU {load}" }
end
```

- **The processor is `Cpu`, the memory is `Memory`.** `cpu` gives `load` (the busy share of the time since the last sample, from 0.0 to
  1.0) and `cores` (the same for each online core, in the kernel's order). `memory` gives `total`, `used`, `available`, `swap_total`
  and `swap_used` in bytes. `used` is the total less the available memory, as the kernel counts it.
- **The first processor value takes a moment.** The processor needs two samples; the second comes after the interval or a quarter of a
  second, whichever is shorter. Until then `cpu` is `None`. The memory is there with its first sample.
- **Readers share a measurement.** Two readers with the same interval read the same samples; another interval has its own, so each load
  is over the time of its own interval. A time under 100 ms counts as 100 ms.
- **Nothing is measured without a reader.** The package starts its thread at the first reader and ends it with the last one, so a program
  that shows no value wakes up for nothing.
- **None means nothing to show.** When `/proc/stat` or `/proc/meminfo` is missing or broken, the value is `None`, with no message. A counter
  that runs backwards (a suspend, a core that went offline) starts the processor again, so a load is never below 0.0 or above 1.0.
- **A headless run shows none.** Without `--fake system=FILE` a run gives `None` for every value. The file gives the values and their changes
  over time; the readers see them at their own interval, under the fake clock.
- **The cost.** A reader at one second costs little: the measurements of a release build are in ADR 0121 (#344).
