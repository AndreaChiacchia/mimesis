# Mimesis

[![CI](https://github.com/AndreaChiacchia/mimesis/actions/workflows/ci.yml/badge.svg)](https://github.com/AndreaChiacchia/mimesis/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/AndreaChiacchia/mimesis?include_prereleases&sort=semver)](https://github.com/AndreaChiacchia/mimesis/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

> *Mimesis* (Greek, μίμησις): the faithful representation of the real thing.

Mimesis is a fork of [RedLarp](https://github.com/snakeed/RedLarp), the AMD Radeon build of [LarpCity `larp`](https://github.com/larpcity/larp): a compatibility layer that runs an Xbox Series title natively on Windows, from game files you supply. It collects fixes from LarpCity pull requests and other forks, ports them faithfully, and ships them as one tested build that aims to look, sound and behave like the console.

**This repository contains no game files, code or assets.** You need your own copy of the game. The project is not affiliated with or endorsed by the game's developer or publisher.

## Principles

1. **Fidelity first.** The picture, sound and behaviour should match the console. A change that gives up accuracy for speed does not land.
2. **Then performance and stability, measured.** Optional or riskier changes get a `LARP_*` switch, and the launcher's **Safe** profile turns the current version's switches off.
3. **Faithful ports.** A port keeps its original author and says where it comes from. LarpCity PRs are ported one commit per upstream commit, titled `PR #N: <original title>`. Any difference from the original is written in the commit.
4. **Honest releases.** Every release says what it does to the shader cache (NONE, PARTIAL or FULL). When a port causes a regression, it is reverted first and fixed afterwards.

## Install

1. Set up a working **larp v1.3.0** `Larp\` folder from [LarpCity's v1.3.0 release](https://github.com/larpcity/larp/releases/tag/v1.3.0), following the [quick start](docs/setup-and-quickstart.md).
2. Download the latest `mimesis-vX.Y.Z-windows-amd-UPDATE.zip` from [Releases](https://github.com/AndreaChiacchia/mimesis/releases). Check it against the SHA-256 in the release notes: `Get-FileHash .\the-file.zip`.
3. Extract it over the `Larp\` folder. Your saves, settings and shader cache are kept.
4. Start **`mimesis.cmd`** and pick a profile. The window title shows `LarpCity mimesis-vX.Y.Z-amd`.

`mimesis.cmd` clears every `LARP_*` variable set outside it (in a console or in Windows), then sets its own and the chosen profile's. To pass one with the launcher, add it to a profile's `Env` in `bin\mimesis.ps1` (a new release overwrites that file), or use the `F10` / `settings.ini` setting where there is one. `mimesis.cmd -DryRun` lists what the game would get.

| Profile | When to use it |
|---|---|
| [1] Recommended | Start here: the build as it comes. |
| [2] Safe | The game crashes or misbehaves: turns off the current version's GPU changes that have a switch. The new GPU buffer heaps have none and stay on. |
| [3] Foliage fix off | The card is lost while the AMD foliage-outline fix is on. |
| [4] GPU crash capture | Reporting a lost card: adds D3D12 DRED details to the log. |
| [5] Measure GPU time | Logs the card's time for each kind of work. |
| [6] AMD uniform loads | Experimental: compute programs use fewer GPU registers. |
| [7] CPU priorities | Experimental, for a busy or slower processor. |

If a release says **Cache: FULL**, the first start recompiles the shaders. Keep your `cache\` folder, because it is invalidated automatically.

Every push to `main` also produces a test build under [Actions → Dev build](https://github.com/AndreaChiacchia/mimesis/actions/workflows/dev-build.yml). These builds are kept for 90 days, and their window title shows `LarpCity dev`.

## What's in it

On top of larp v1.3.0 (AMD):

| From | What it adds |
|---|---|
| [RedLarp](https://github.com/snakeed/RedLarp) by SnakeD | AMD fixes, CPU and GPU work, LarpCity PRs picked for testing, and the profile launcher (`mimesis.cmd` here) |
| LarpCity's weather fix ([9dfdfee8](https://github.com/larpcity/larp/commit/9dfdfee8bef9b2aeb10d17e69575e45dee8efdbc)) by gamingwithhomie, from [#3744](https://github.com/larpcity/larp/pull/3744) and [#4458](https://github.com/larpcity/larp/pull/4458) | The game's stuck weather and season put right (`F10` *Weather fix* / `LARP_WEATHER_FIX`; on by default here, off in LarpCity) |
| [dasidk/bandaid](https://github.com/dasidk/bandaid) | `LARP_INFLATE=libdeflate` and `LARP_ARENA_KEEP` (on in `mimesis.cmd`, off in Safe) |
| LarpCity [#2998](https://github.com/larpcity/larp/pull/2998) | Fog tile worklists stay within the visible grid |
| LarpCity [#3260](https://github.com/larpcity/larp/pull/3260), [#3261](https://github.com/larpcity/larp/pull/3261) | Mirror makeup without glossy or dark-brown faces |
| LarpCity [#5399](https://github.com/larpcity/larp/pull/5399), [#4910](https://github.com/larpcity/larp/pull/4910), [#4404](https://github.com/larpcity/larp/pull/4404), [#5400](https://github.com/larpcity/larp/pull/5400) | Less stutter when aiming, and in the phone, binoculars and inspect views |
| LarpCity [#3450](https://github.com/larpcity/larp/issues/3450), patch by pedrovl97-netizen | Hair, wigs and beards without one-frame colour flashes (`LARP_HAIR_TABLES`, on by default; off in Safe) |
| Dddokter's heap allocator ([982592ac](https://github.com/Dddokter/larp-upstream/commit/982592ac43b76b116d97a83a521cfc4812aeebd8)), on LarpCity [#4363](https://github.com/larpcity/larp/pull/4363) and [#4620](https://github.com/larpcity/larp/pull/4620) | Fewer GPU buffer heaps created and destroyed in play, a bounded amount kept empty, and a retry after a transient out-of-memory (no switch; on in Safe too) |
| LarpCity v1.3.1: [#2469](https://github.com/larpcity/larp/pull/2469), [#4499](https://github.com/larpcity/larp/pull/4499), [#4014](https://github.com/larpcity/larp/pull/4014), [#5470](https://github.com/larpcity/larp/pull/5470) and storage, loader and warm-manifest fixes | Less stutter in missions and after loads; the session watch line in `play.log` (`LARP_SESSION_WATCH`) |
| LarpCity v1.4-rc.1: [#3372](https://github.com/larpcity/larp/pull/3372), [#6491](https://github.com/larpcity/larp/pull/6491), [#3700](https://github.com/larpcity/larp/pull/3700), [#4283](https://github.com/larpcity/larp/pull/4283), [#3635](https://github.com/larpcity/larp/pull/3635) with cjt42554-crypto's worker fallback ([0a18f261](https://github.com/cjt42554-crypto/larp/commit/0a18f261cd83c49ac95f87bccee55f5c8648e3fc)), [#3958](https://github.com/larpcity/larp/pull/3958), [#2068](https://github.com/larpcity/larp/pull/2068), [#3387](https://github.com/larpcity/larp/pull/3387) | Card waits that end when the card is lost, staged views let go when the game releases a resource, the pipeline wait budget kept for the newest frame, faster texture placement and large detiles, local-shadow denoise records, and shader translator fixes (no switch; on in Safe too) |

The details for each version are in [CHANGELOG.md](CHANGELOG.md).

## Versioning

This fork has its own [SemVer](https://semver.org) line, separate from LarpCity's version numbers. Always write the name with the version, for example **Mimesis 1.0.0**, because LarpCity has its own v1.0.x releases.

| Bump | When |
|---|---|
| PATCH `1.0.x` | Fixes only. Cache: NONE whenever possible. |
| MINOR `1.x.0` | New ports or features. May change the shader cache. |
| MAJOR `x.0.0` | A new upstream base, so you install over a different larp package. |

Pre-releases are tagged `vX.Y.Z-rc.N`. GitHub marks them **Pre-release**, and they are for testing before the stable tag.

## Reporting bugs

Run `bin\larp.exe zip-logs` in the `Larp\` folder and check the zip for personal information. Attach it to an [issue](https://github.com/AndreaChiacchia/mimesis/issues) with your GPU, driver, CPU, RAM, the profile you picked and the build name from the title bar. For GPU hangs (`0x887A0005` / `0x887A0006`), use profile [4]. Common errors are covered in [troubleshooting](docs/troubleshooting-and-crashes.md).

If a bug also happens on plain larp v1.3.0, report it upstream at [larpcity/larp](https://github.com/larpcity/larp/issues).

## Documentation

LarpCity's guides also apply to this fork:

- [Setup, quick start and save migration](docs/setup-and-quickstart.md)
- [Troubleshooting, exit codes and crash offsets](docs/troubleshooting-and-crashes.md)
- [Controls, mouse and keyboard, DualSense and mods](docs/controls-and-input.md)
- [FAQ](docs/faq.md)
- [CLI and `LARP_*` environment variables](docs/environment-variables.md)
- [Syncing with upstream](docs/fork-sync.md) (in Portuguese)

## Building from source

You need Windows 10/11 x64, the Visual Studio 2022 C++ Build Tools and the Windows 10/11 SDK (`dxc.exe`). `rust-toolchain.toml` pins the Rust version, and rustup installs it.

```powershell
cargo test --workspace
cargo build --release -p larp
.\tools\package-update.ps1 -Title "Mimesis local" -Zip out\mimesis-local-windows-amd-UPDATE.zip
```

The build is `target\release\larp.exe` plus `target\shader-replace\`. The package script lays them out as an UPDATE folder in `out\package\`. The DLSS, FSR and Agility SDK files come from the larp v1.3.0 package. To run a build in place, see [LarpCity's notes](https://github.com/larpcity/larp#running-a-source-build-in-place). Set `LARP_BUILD` at build time to name the build in the title bar and the log.

## Releasing

1. Add a `## [X.Y.Z] - YYYY-MM-DD` section with a `Cache:` line to [CHANGELOG.md](CHANGELOG.md). To start it, `bash tools/release-notes.sh --draft` prints the commits since the last release, grouped.
2. Tag and push with `git tag vX.Y.Z` and `git push origin vX.Y.Z`. Alternatively, run **Actions → Release → Run workflow** on `main` with the version.
3. The [Release workflow](.github/workflows/release.yml) runs the tests and builds with `LARP_BUILD=mimesis-vX.Y.Z-amd`. It then publishes the UPDATE zip, with the changelog section, install steps, SHA-256 sums and the full commit list as notes. A tag with a suffix (`v1.1.0-rc.1`) is published as a pre-release.

## Credits and license

- **[RedLarp](https://github.com/snakeed/RedLarp)** by SnakeD: the base of this fork.
- **[LarpCity `larp`](https://github.com/larpcity/larp)** and its contributors, together with its own foundations: CNF's original `larp` (`1c2a608`), [VIctory](https://github.com/Marvisak/VIctory) by Marvisak, [Darner](https://github.com/tyr0nsur/Darner), and [XCL](https://github.com/ivall/xcl) by ivall as a behavioural reference.
- **Ported work:** gamingwithhomie, FIocker and boludoz (LarpCity's weather fix), [sov87](https://github.com/sov87/larp-weather-fix) (weather, through 1.1.0-rc.4), [Dddokter](https://github.com/Dddokter/larp-upstream) (heap allocator), zorde23 (rain port, through 1.1.0-rc.4), cjt42554-crypto (detile worker fallback), [geektechniquestudios](https://github.com/geektechniquestudios/larp) (fog tiles), [dasidk/bandaid](https://github.com/dasidk/bandaid) by way of CNF-KittyGasm (inflate, arena), and the author of every ported LarpCity PR, who stays the author of their commits.

<details>
<summary>LarpCity community contributors and maintainers</summary>

- **Core reviewers, GPU, shaders, memory and stability:** `@vanya890`, `@ZerefDragnee1l`, `@Kal0s-design`, `@weidana678-star`, `@snakeed`, `@erdtreefaithful`, `@yyc160`, `@kadiratesdev`, `@ambrosia-works`, `@Lakanya`, `@smacket-dev`, `@prikhi`, `@SteamEngineAmur`, `@ExzoTikStyle`, `@unluckiestly`, `@mikakod`, `@az1111mb`, `@HolyRoses`, `@DriifterSelf`, `@Logan1h`, `@iws322112`, `@rtho782`, `@kirksw`, `@talfour`, `@Sans0001010`, `@owsware`, `@Bud-Open`, **Mitto** (`drawn-pipelines.txt` hot-PSO residency design).
- **AMD RDNA debugging, live-quads breakthrough and community forks:** `@Dyll-Dot`, `@Skilletz-ttv`, `@Spo7ty`, `@iceboerg00` (`larp-amd`), `@Bov3rs` (`larp-amd`), `@Zelbrad` (`VIda-LARP`), `@StormicK` (`larp-amd-linux`), `@MrStuffnStuff` ([`MrStuffnStuff/larp-amd-linux`](https://github.com/MrStuffnStuff/larp-amd-linux)).
- **Linux, SteamOS and Proton:** `@cadae`, `@r32601366`.
- **Controls, input, ultrawide, UI and localisation:** `@greedtv92`, `@IndianStalker`, `@Kassadd`, `@860776819`, `@Logard0`, `@Lynat1k`, `@Wraithstalker90`, `@H-Bole`, `@Magn-coder`, `@SheppardX`, `@Omnicrash`, `@compl3xity1337`.
- **Fluxer community moderators:** **Xinsys** and **NotPecunia**.

</details>

Licensed under **GPL-3.0-or-later**. See [LICENSE](LICENSE).
