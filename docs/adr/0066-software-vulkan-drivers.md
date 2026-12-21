# 0066: software Vulkan drivers hidden for a bar on a display

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Follows ADR 0037 (the idle budget) and ADR 0063 (the
GPU presentation); ADR 0065 covers the run-time libraries.

## Context
The user measured the sample bar on niri (Intel Iris Xe, NixOS, Mesa 26.3): idle 61.8 MB VmRSS and 59.7 MB PSS. The
Vulkan loader loads every installed driver when the instance is created. Here that is lavapipe (`libvulkan_lvp.so`, which
pulls in `libLLVM.so`, 22 MB resident) and dzn, although wgpu then picks the Intel GPU. With `VK_LOADER_DRIVERS_SELECT='*intel*'`
the same bar idles at 34.1 MB VmRSS and 29.9 MB PSS; the anonymous memory falls from 16.3 MB to 10.7 MB. The budget of
ADR 0037 is under 40 MB VmRSS.

## Decision
1. **A run on a display hides the software drivers.** `kachel run` without `--headless`, with `WAYLAND_DISPLAY` set and
   non-empty, sets `VK_LOADER_DRIVERS_DISABLE='*lvp_icd*,*dzn_icd*'` before any thread starts (`hide_software_drivers`).
   It does this only when none of `VK_ICD_FILENAMES`, `VK_DRIVER_FILES`, `VK_ADD_DRIVER_FILES`, `VK_LOADER_DRIVERS_SELECT`
   and `VK_LOADER_DRIVERS_DISABLE` is set to a non-empty value: a user who names the drivers chooses them.
2. **Headless runs and tests keep lavapipe.** `kachel render`, `kachel run --headless` and the tests set `VK_ICD_FILENAMES`
   to the lavapipe ICD, so the filter does not apply to them.
3. **E0028 says what was hidden.** When no adapter is found and the drivers were hidden, the message ends with the hint
   that kachel hid lavapipe and dzn and that `VK_LOADER_DRIVERS_SELECT='*'` uses them.
4. **A failed frame ends the run.** A frame the GPU cannot draw ends the run with its error (ADR 0063, amendment of
   2026-12-21). Without this, a bar without a driver stayed open and showed nothing.

## Alternatives
- Always hide the software drivers, also for headless runs: the headless runs and goldens need lavapipe, and the
  variables are the only way to pick it.
- Leave the drivers loaded and document `VK_LOADER_DRIVERS_SELECT='*intel*'`: every bar then costs 28 MB of RSS unless the
  user knows the variable.

## Consequences
- A machine whose only Vulkan driver is a software one needs `VK_LOADER_DRIVERS_SELECT='*'` for a bar. The driver must
  also be found by the loader: in the devshell lavapipe is found only through `VK_ICD_FILENAMES`, so `*` alone shows no
  driver there (measured: E0028 with `VK_LOADER_DRIVERS_SELECT='*'` alone; the bar runs with that variable and
  `VK_ICD_FILENAMES` both set).
- `flake.nix` says that kachel never sets `VK_ICD_FILENAMES`. The comment is updated: kachel sets
  `VK_LOADER_DRIVERS_DISABLE` for a run on a display, and only in the case of point 1.
- The E0028 hint is shown only when the software drivers were hidden by kachel; other E0028 messages are unchanged.
- The measured numbers are from the user's niri machine. The development container has lavapipe as its only driver, so
  the idle RSS was not measured with a real GPU here.

## Amendment (2026-12-21): select the drivers of the GPU
The user measured the merged filter on niri (Intel Iris Xe, kernel driver i915, Mesa 26.3): lavapipe and dzn are gone,
but `libLLVM.so` (22 MB resident) stays mapped and `libvulkan_asahi.so` is loaded too. Neither `libvulkan_intel.so` nor
`libvulkan_asahi.so` links LLVM, so the loader opened another driver that does (probably RADV), which found no device
and was closed, but LLVM cannot be unloaded once loaded. Hiding every Mesa driver by name chases a list without end. With
`VK_LOADER_DRIVERS_SELECT='*intel*'` the same bar had 34.1 MB VmRSS and no LLVM.

The rule is now:
1. **Select by kernel driver.** `choose_vulkan_drivers` reads the kernel driver of each render node
   (`/sys/class/drm/renderD*/device/driver`) and sets `VK_LOADER_DRIVERS_SELECT` to the globs of the known kernel drivers
   (`KERNEL_DRIVERS` in `kachel-render`: i915 and xe to `*intel*`, amdgpu and radeon to `*radeon*`, nouveau, nvidia, msm,
   asahi, panfrost and panthor, v3d and vc4, virtio_gpu). The globs match the ICD manifest names of Mesa and NVIDIA.
2. **Fallback: hide the software drivers.** When no render node or no known kernel driver is found, kachel sets
   `VK_LOADER_DRIVERS_DISABLE='*lvp_icd*,*dzn_icd*'` as before (point 1 of the decision above).
3. **The user variables still decide.** When one of `DRIVER_VARIABLES` is set to a non-empty value, kachel sets nothing.
4. **E0028 names the choice.** For a selection the message names the loaded drivers and says that
   `VK_LOADER_DRIVERS_SELECT='*'` loads them all; for the fallback the hint is as in point 3 of the decision.

The `VK_LOADER_DRIVERS_SELECT='*'` escape stays. The numbers of the Context and the consequences above stand for the
fallback path; the selection is what the user measured.
