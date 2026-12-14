# Changelog

Each release of this fork, newest first. Versions are this fork's own [SemVer](https://semver.org) line, not LarpCity's numbers (see [Versioning](README.md#versioning)). Each entry starts with what updating does to your shader cache.

Before tagging a release, add its section here: `bash tools/release-notes.sh --draft` prints a draft from the commits since the last release. The Release workflow publishes the section as the release notes.

## [Unreleased]

## [1.1.0-rc.6] - Unreleased

Pre-release for testing: 1.1.0-rc.5 plus eight fixes from LarpCity v1.4-rc.1, for card waits, texture heaps, large textures, local shadows and the shader translator. Extract it over a larp v1.3.0 `Larp\` folder, or over Mimesis 1.0.0 or any 1.1.0 release candidate.

Cache: FULL. Two of the fixes change the shader translator (LarpCity #3387 and #2068), and one changes four replacement shaders (#3958). The first launch after updating rebuilds the translations by itself, so it takes longer than usual. Keep your `cache\` folder: there is no need to delete it.

The LarpCity fixes below have no switch, as upstream: profile [2] Safe does not turn them off.

### Performance
- Large textures are detiled on up to four threads. A mip of 16 MiB or more (a 4K mip 0 that is uncompressed or in a 16-byte-block format such as BC7, or a 3D mip of many slices) is split into bands of rows: one band runs on the calling thread, the others on helper threads from a budget of three for the whole process, so detiles that overlap start at most three helpers between them. Smaller mips, such as a 4K mip 0 in BC1 (8 MiB), stay on one thread, where starting threads costs more than it saves. Upstream measured 16 MiB detiles 25-29% faster on a Ryzen 9 5950X. LarpCity [#3635](https://github.com/larpcity/larp/pull/3635) by byburak3525.
- If a helper thread cannot be started, the bands already started finish and the calling thread detiles the rest, instead of failing with a panic. A follow-up to #3635 by cjt42554-crypto ([0a18f261](https://github.com/cjt42554-crypto/larp/commit/0a18f261cd83c49ac95f87bccee55f5c8648e3fc)).
- A texture heap with no room for a texture says so at once, instead of first walking every free piece it has. A texture is offered to each heap of its pool in turn, so every placement paid that walk in each heap that refused it. D3D12 Memory Allocator's search now starts where VulkanMemoryAllocator's own fix starts it; the place chosen for a texture is the same. LarpCity [#3700](https://github.com/larpcity/larp/pull/3700) by popgirl993.
- The half second a frame may spend waiting for pipelines is the newest frame's. A recording thread still on an older frame no longer resets it, so two threads on different frames can no longer each wait the whole half second in turn. LarpCity [#4283](https://github.com/larpcity/larp/pull/4283) by jfm1894.

### Stability
- Waits on the card end when the card is lost, in every build. They check once a second whether the GPU device was removed, and a removed device ends the run with a message instead of leaving the game hung. Before, only builds with the debugging aids checked; release builds waited without limit. A long wait on a card that is still there carries on: `play.log` says `card wait: not ended after 10 s`, then every 60 s that it is still waiting, and `card wait: ended after all` when it ends. A host submission that has not finished after 5 s is said in `play.log` and checked the same way. LarpCity [#3372](https://github.com/larpcity/larp/pull/3372) by larping-clanker.
- When the game releases a resource, the views of it that are still staged are let go at once, before its host copy is retired, and after the descriptor tables' locks are released. Before, they waited for a later sweep, still holding the resource's host copy. LarpCity [#6491](https://github.com/larpcity/larp/pull/6491) by ExzoTikStyle, which supersedes #4831 and builds on ZorionTen's and Altroo's work. The hair fix's cleanup when a texture is released is unchanged.

### Fidelity
- Local shadows: in the four replacement shaders of the local-shadow trace passes, the shader compiler moved a wave ballot into both arms of a branch, so one denoise record of each wave could be lost. They now count on the ballot taken before the branch. LarpCity [#3958](https://github.com/larpcity/larp/pull/3958) by Hoernchen.
- A console program written for 64-lane waves, run on a GPU in 32-lane waves, in a group whose size is not a multiple of 32: the last, partial wave now takes the group's final threads. Before, a full wave could reach past the end of the group and leave a gap in its threads. LarpCity [#3387](https://github.com/larpcity/larp/pull/3387) by Xyzstk.
- The shader translator reads `v_nop`, `v_pipeflush` and `v_clrexcp` at their true length, so the instruction after them is no longer misread, and a VOP3 `v_cmpx` compare writes the execution mask, as on the console. LarpCity [#2068](https://github.com/larpcity/larp/pull/2068) by Yoshi-233.

### Known limits
- Not yet seen in game on Windows in Mimesis. CI built the release, checked the diagnostics build and passed every unit test. #3387's hardware test, which needs a GPU with 32-lane waves, has not been run.
- Not yet checked on Radeon: cold and warm starts, repeated reloads, hair and texture changes, terrain visibility, and local shadows at medium through ultra.
- Not yet run outside CI: the tests with `--locked` and `--no-fail-fast`, a comparison with rc.5 on the same Intel hardware (where the `med3_bit2` and `perm_b32` comparisons already failed), Windows blob isolation on hardware (CI's PR #376 blob test passed), and a forced failure to start each detile helper thread: the fallback has no test of its own.

If loads, textures, hair or local shadows change for you (better or worse), or the game stops with a `card wait` line in `play.log`, say so in an issue with your GPU, driver, the profile you picked, and the `card wait` lines from your `play.log`.

## [1.1.0-rc.5] - 2026-12-14

Pre-release for testing: 1.1.0-rc.4 with LarpCity's own weather fix in place of sov87's, and without the rain switches. Extract it over a larp v1.3.0 `Larp\` folder, or over Mimesis 1.0.0 or any 1.1.0 release candidate.

Cache: NONE. No shader or pipeline changes: updating from Mimesis 1.0.0 or any 1.1.0 release candidate keeps your compiled shaders. Only the weather hooks change, and they run on the CPU.

### Fidelity
- Weather: sov87's weather progression (a 3-byte patch and ten detours) is replaced by LarpCity's weather fix ([9dfdfee8](https://github.com/larpcity/larp/commit/9dfdfee8bef9b2aeb10d17e69575e45dee8efdbc)) by gamingwithhomie, from FIocker's [#3744](https://github.com/larpcity/larp/pull/3744) and boludoz's [#4458](https://github.com/larpcity/larp/pull/4458) (a port of lowbit/ps5-gta6-weather), ported as is. It places one hook at the entry of the game's weather update, and only when 23 of the game's instructions and the first bytes of 4 functions match build 1.0.2.1. It clears a weather hold whose time is past. It lets go of a weather type a script forced and left on, ten in-game minutes after a save or after a whole in-game day, never during a timed transition. It sets the season of the furthest story chapter reached, only forward. See [docs/weather.md](docs/weather.md).
- The weather fix is on by default in Mimesis, as sov87's was; LarpCity ships it off. To turn it off, use `F10` → *Weather fix* (Classic: the Picture page; New Look: Display → Weather) and restart, or set `weather_fix = off` in `settings.ini`. `LARP_WEATHER_FIX=0` also turns it off and wins over the file, but `mimesis.cmd` clears every `LARP_*` variable set outside it: with the launcher, use `F10` or `settings.ini`, or add the variable to a profile in `bin\mimesis.ps1`. Profile [2] Safe leaves the fix on, as it left sov87's.
- The rain switches are gone: LarpCity [#5618](https://github.com/larpcity/larp/pull/5618)'s rain sky and linear rain (`LARP_WEATHER_RAIN_SKY`, `LARP_WEATHER_RAIN_LINEAR`, `LARP_WEATHER_RAIN_LINEAR_EXP`). Rain from the weather calendar is drawn with the game's own sky and coverage curve again, as in LarpCity. The three variables are ignored, and profile [2] Safe no longer sets them.

### Known limits
- LarpCity's weather fix is experimental: upstream knows of no run yet on a save that has the stuck weather. It has not yet been seen in game on Windows in Mimesis.
- The weather still changes slowly, on the game's own schedule: with the fix on, expect the sky to start changing within an in-game day or two (about 48 minutes each). Winter is mostly clear by design. The `F10` row is read once at start, and turning the fix off does not take a season back.
- Calendar rain can look lighter than in rc.4 without the rain sky and linear rain. No weather or rain change in any Mimesis release has touched audio. Calendar rain without its sound (reported on LarpCity #5618, in cases where rain was already falling when the save loaded) is not addressed here.
- Not yet confirmed in game: weather picked on the World page may be let go like a weather a script left on, about 20 seconds after a save or after an in-game day, with `weather fix: let go of a weather lock a script left behind` in `play.log`. sov87's fix released a forced weather the same way, after 30 seconds or 2 minutes. To keep a World page weather, turn the weather fix off.

If the weather or rain changes for you (better or worse), say so in an issue with the `weather fix:` lines from your `play.log`, and whether rain was already falling when you loaded.

## [1.1.0-rc.4] - 2026-12-13

Pre-release for testing: 1.1.0-rc.3 plus a reworked heap allocator for GPU buffers, and LarpCity #5618's latest rain updates with Mimesis follow-ups. Extract it over a larp v1.3.0 `Larp\` folder, or over Mimesis 1.0.0 or any 1.1.0 release candidate.

Cache: NONE. No shader or pipeline changes: updating from Mimesis 1.0.0 or 1.1.0-rc.1 to rc.3 keeps your compiled shaders. (`tools/release-notes.sh` reads the change to `pipeline/make.rs` as a pipeline change. The allocator only reads the Windows commit figure the pipeline guard already samples, and its 4 GiB floor. No shader, pipeline key, cache file or blob folder changes.)

The heap changes have no switch, as upstream: profile [2] Safe leaves them on.

### Performance
- GPU buffer heaps (the 128 MiB blocks buffers are placed in) are created and destroyed less often in play, and the memory kept in empty ones is bounded. Each of the four kinds keeps one warm empty heap. After a burst, up to three more of each kind stay for 10 seconds while the card, RAM and Windows commit have room: at most 384 MiB more on the card, and 512 MiB more in system memory across the three system-memory kinds. Two threads that run out of room in the same kind no longer each create a heap: heaps of a kind are created one at a time. By Dddokter ([982592ac](https://github.com/Dddokter/larp-upstream/commit/982592ac43b76b116d97a83a521cfc4812aeebd8)): an improved version of the heap handling proposed in LarpCity [#3571](https://github.com/larpcity/larp/pull/3571), written while reviewing it. #3571's own commits are not in this release: its smaller upload blocks and texture queue are held back until hardware tests show they help. Dddokter's change builds on LarpCity [#4363](https://github.com/larpcity/larp/pull/4363) by RussianSanta12 (the free-range bookkeeping, now tested without a device).

### Stability
- When Windows or the driver is out of memory while making a heap, that heap kind cools down and tries again later. Before, one failure stopped Mimesis making heaps of that kind for the rest of the session: once the existing ones were full, buffers of that kind were committed resources. Other errors still do that. LarpCity [#4620](https://github.com/larpcity/larp/pull/4620) by cjt42554-crypto. With Dddokter's change, an out-of-memory failure first releases every empty heap of every kind, and retries at once only if one was released.
- Mimesis's over-budget reclaim (when the card says it is over its memory budget) still releases every empty heap, each kind's warm one included. It now uses the same release path as the idle trim and the out-of-memory rescue, so no heap is released twice. `LARP_OVERBUDGET_RECLAIM=0`, and profile [2] Safe, turn off only this reclaim: the idle trim and the out-of-memory rescue still run.

### Fidelity
- Rain sky: LarpCity [#5618](https://github.com/larpcity/larp/pull/5618)'s updates through [76898aeb](https://github.com/zorde23/larp/commit/76898aeb84bd78a597b748006c01019135053633), ported by zorde23 ([Mimesis #3](https://github.com/AndreaChiacchia/mimesis/pull/3)). The sky change is written under the game's script mutex, taken without waiting. The game holds that mutex while its weather functions set up a transition, so the change is never written while one is being set up. The 2-minute wait for a rain type on screen to go counts only while that mutex is free. A type table that will not take a write is left alone.
- Mimesis follow-ups to the rain sky:
  - The mutex's owner is read atomically, and the types on screen are read with the mutex held.
  - A rain type that comes on screen while the change waits (shower after drizzle, say) starts the 2-minute wait again. Before, after drizzle had waited its 2 minutes, a shower that had just appeared could have its sky cut at once.
  - If another thread takes the mutex just before the change is written, the wait starts again too, instead of the next try writing at once under a rain type still shown.
  - A type table left alone because it would not take a write is tried again once the game loads a table anew, instead of for the rest of the session.
- Rain is still on by default: `LARP_WEATHER_RAIN_SKY=0` or `LARP_WEATHER_RAIN_LINEAR=0` turns either off, and profile [2] Safe turns both off. sov87's weather progression (`LARP_WEATHER_FIX`) and the rain coverage curve are unchanged. Game build 1.0.2.1 only.

### Known limits
- Not yet measured on hardware: heap counts, card memory, Windows commit and stutter against 1.1.0-rc.3 on AMD.
- The rain sky is changed once a session (again if the game loads its weather types anew), normally while no rain type is shown, so nothing on screen jumps. If you load into rain that is still shown after 2 minutes, the change is made then and that rain's sky switches at once, without a transition.
- Not yet seen in game on Windows: a natural transition from drizzle to shower with the rain sky, and the rain sky with the other profiles. Rain streaks in the air can still look faint next to the rain's sound and splashes.

If stutter, memory use or rain changes for you (better or worse), say so in an issue with your GPU, driver, RAM and page file size, the profile you picked, and the `card memory`, `commit` and `weather rain sky` lines from your `play.log`.

## [1.1.0-rc.3] - 2026-12-12

Pre-release for testing: 1.1.0-rc.2 plus stutter and loading fixes from LarpCity v1.3.1, and a follow-up to the hair fix. Extract it over a larp v1.3.0 `Larp\` folder, or over Mimesis 1.0.0, 1.1.0-rc.1 or 1.1.0-rc.2.

Cache: NONE. No shader or pipeline changes: updating from Mimesis 1.0.0, 1.1.0-rc.1 or 1.1.0-rc.2 keeps your compiled shaders.

The LarpCity fixes below have no switch, as upstream: profile [2] Safe does not turn them off.

### Performance
- Fewer pipelines made again in missions and after loads. One reading of less than 4 GiB of free Windows commit (a browser opening, or a page file Windows had not grown yet) stopped Mimesis keeping drawn pipelines and quad mask variants for the rest of the session, so places you came back to made theirs again, a stutter each. The pause now ends once 6 GiB are free again, counts the room the page file can still grow by, and is checked as pipelines finish. If your `play.log` says `commit headroom fell below 4 GiB`, this is for you. LarpCity [#2469](https://github.com/larpcity/larp/pull/2469), [#4499](https://github.com/larpcity/larp/pull/4499).
- DirectStorage: the game's real-time requests keep their place ahead of high-priority ones instead of being merged with them. LarpCity [#4014](https://github.com/larpcity/larp/pull/4014).
- Shadow buffers that are removed or replaced are freed after the buffer table's lock is let go, not while it is held. LarpCity [#5470](https://github.com/larpcity/larp/pull/5470).

### Stability
- DirectStorage's decoded-result store stops taking entries when storing one would leave less than 10 GiB free on the drive, instead of growing until the drive is full (reported upstream as crashes after long sessions). A drive whose free space cannot be read is treated as having none. LarpCity [#5356](https://github.com/larpcity/larp/pull/5356), [#5065](https://github.com/larpcity/larp/pull/5065).
- A read unlock of the write-combined heap no longer ends an open write lock at the same address. LarpCity [#5466](https://github.com/larpcity/larp/pull/5466).
- The loader forgets a cached answer about the next code page after 4096 uses, so a page freed or reprotected since cannot fault in the exception handler. LarpCity [#4362](https://github.com/larpcity/larp/pull/4362).
- Pipeline cache files are synced to disk before they are renamed into place, and an empty one is converted again instead of kept as a hit. LarpCity [#4355](https://github.com/larpcity/larp/pull/4355).
- The warm manifest (the list of pipelines described at start) is kept when larp's own folders move, or when `LARP_STALL_S`, `LARP_STACKS`, `LARP_STACKS_AT_KILL` or `LARP_TITLE_WATCHDOG` is set. It also tells D3D12 runtimes apart by their contents. LarpCity [#3899](https://github.com/larpcity/larp/pull/3899), [#3772](https://github.com/larpcity/larp/pull/3772), [#3062](https://github.com/larpcity/larp/pull/3062).

### Fidelity
- Hair fix follow-up: a texture the game makes at the address of a released hair colour texture is no longer taken for one, so its copies are read when the list is submitted, as any other's. `LARP_HAIR_TABLES=0` still turns the hair fix off, and so does profile [2] Safe.

### Diagnostics
- A `session watch` line in `play.log` once a minute: frame rate and GPU wait beside the session's best minute, and the layer's memory by pool, with a warning when the GPU wait jumps. The memory lines now end with the process and system commit. `LARP_SESSION_WATCH=0` turns the session watch off. From LarpCity v1.3.1. The opt-in `LARP_RESIDENCY_ALIAS_POOL` from the same change is left out: Mimesis already gives the shared alias pool high residency priority.

If missions or loads still stutter, say so in an issue with your GPU, driver, RAM and page file size, and the `commit` and `session watch` lines from your `play.log`.

## [1.1.0-rc.2] - 2026-12-12

Pre-release for testing: 1.1.0-rc.1 plus a fix for flickering hair. Extract it over a larp v1.3.0 `Larp\` folder, or over Mimesis 1.0.0 or 1.1.0-rc.1.

Cache: NONE. No shader or pipeline changes: updating from Mimesis 1.0.0 or 1.1.0-rc.1 keeps your compiled shaders.

### Fidelity
- Hair, wigs and beards no longer flash another hair's colour for a frame (most visible at a 30 fps cap, and on the wig in the mission where you put it on). The two small textures that hold the colours of the hair on screen are now copied when the game records the copy, not later when the list is submitted, by which time the game could have written the next frame's rows there. Every other copy is unchanged. On by default; `LARP_HAIR_TABLES=0` turns it off, and so does profile [2] Safe. From the patch pedrovl97-netizen posted on LarpCity [#3450](https://github.com/larpcity/larp/issues/3450) (not a pull request upstream). Its author measured the flicker going from 15-59 a minute to none, on NVIDIA; not yet tested on AMD.

If your hair or the wig still flickers (or now looks wrong), say so in an issue with your GPU, driver, frame rate cap and the profile you picked.

## [1.1.0-rc.1] - 2026-12-12

Pre-release for testing: Mimesis 1.0.0 plus rain from the weather calendar, on by default. Extract it over a larp v1.3.0 `Larp\` folder, or over Mimesis 1.0.0.

Cache: NONE. No shader or pipeline changes: updating from Mimesis 1.0.0 keeps your compiled shaders.

### Fidelity
- Rain from the weather calendar: its rain types (drizzle, shower and the like) rain in free roam instead of drawing a dry sky with almost no rain. Two switches, both on here and off upstream: `LARP_WEATHER_RAIN_SKY=1` gives those types the sky of their base type, and `LARP_WEATHER_RAIN_LINEAR=1` sends light rain's coverage as `K^0.5` (`LARP_WEATHER_RAIN_LINEAR_EXP` sets the exponent). `=0` turns either off, and profile [2] Safe turns both off. Game build 1.0.2.1 only. LarpCity [#5618](https://github.com/larpcity/larp/pull/5618), still a draft upstream: its author tested it on AMD under Linux/Proton, not yet on Windows. Rain streaks in the air can still look faint next to the rain's sound and splashes.
- The rain sky runs next to `LARP_WEATHER_FIX`: it is placed before the weather fix's own hook, so both are active.

If it rains for you (or does not), say so in an issue with your GPU, driver and the profile you picked: that decides whether it stays on for 1.1.0.

## [1.0.0] - 2026-12-11

First release on this fork's own version line: [RedLarp](https://github.com/snakeed/RedLarp) `v1.3.0-amd-redlarp.2` plus the changes below. Extract it over a larp v1.3.0 `Larp\` folder.

Cache: FULL compared with larp v1.3.0 and RedLarp v1.3.0-amd-redlarp.2. The makeup fix changes 221 pixel shaders, so the first start recompiles them. Keep your `cache\` folder.

### Fidelity
- Mirror makeup (Everyday, Evening): no more glossy, plastic-looking or dark-brown faces. LarpCity [#3260](https://github.com/larpcity/larp/pull/3260), [#3261](https://github.com/larpcity/larp/pull/3261).
- Dynamic weather progression and season fixes, on by default (`LARP_WEATHER_FIX=0` turns them off). From [sov87/larp-weather-fix](https://github.com/sov87/larp-weather-fix).

### Performance
- Less stutter when aiming, and in the phone, binoculars and inspect views. LarpCity [#5399](https://github.com/larpcity/larp/pull/5399), [#4910](https://github.com/larpcity/larp/pull/4910), [#4404](https://github.com/larpcity/larp/pull/4404), [#5400](https://github.com/larpcity/larp/pull/5400). The last three are still open upstream.
- `LARP_INFLATE=libdeflate` (DirectStorage inflate) and `LARP_ARENA_KEEP=256` (pager arena pages kept committed), from [dasidk/bandaid](https://github.com/dasidk/bandaid). They are on in `mimesis.cmd` and off in profile [2] Safe.

### Stability
- Atmospheric fog tile worklists stay within the visible grid. LarpCity [#2998](https://github.com/larpcity/larp/pull/2998).

### Packaging
- Releases are built and published by CI: an UPDATE zip, its SHA-256 sums and these notes. The window title shows `LarpCity mimesis-v1.0.0-amd`.
- The fork is named Mimesis. Its launcher is `mimesis.cmd` (RedLarp's `redlarp.cmd`, renamed), and it keeps your last profile choice.
