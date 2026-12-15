# SixM

A multiplayer mod for PC runners: Larp, VODKA and most others. Join a server, see each other, drive, fight and talk together. Each server's game is made of **resources**: Luau scripts the server sends its players. So anyone can host a server and make their own game mode.

**Community:** join us on Fluxer at **https://fluxer.gg/5G405E0X** for help, bug reports, servers to play on and news of new builds.

SixM isn't tied to one runner. It loads into any runner with a mod loader: Larp and its forks (LarpCity, larp-amd, Frontier, Nerr, Neo, MiniXS...), VODKA, Jaxe, Darner, ReVIctory, OceanDrive and more. Runners without a mod loader (CNF Larp, Gimzzy) can't run it. No runner is part of this repository. SixM is independent and not affiliated with Rockstar Games, Take-Two Interactive or FiveM.

## Download and play

**Players: download [SixM-Windows-Launcher.zip](https://github.com/traidy2222/sixm/releases/latest/download/SixM-Windows-Launcher.zip).**

1. Close the game, extract the ZIP and double-click `launcher.bat`.
2. The launcher finds your runner, puts SixM where that runner loads mods from, and starts the game.
3. Press **F8** in the game and choose a server.

**By hand instead:** download [sixm-mod-p11.zip](https://github.com/traidy2222/sixm/releases/latest/download/sixm-mod-p11.zip) and copy **both** `sixm.dll` and `sixm_host.dll` into your runner's mods folder (for Larp-based runners usually `bin/mods`). Keep only one copy of each. Which folder each runner uses is in the [launcher guide](apps/sixm-launcher/README.txt).

`p11` is the network protocol: a game and a server must have the same one. After that SixM updates itself. New here? Read [getting started](docs/players/getting-started.md). Something doesn't work? See [troubleshooting](docs/players/troubleshooting.md).

## What next?

| I want to | Start here |
|---|---|
| play | [Getting started](docs/players/getting-started.md), [playing together](docs/players/playing.md), [all commands](docs/players/commands.md), [what is sent about you](docs/players/privacy.md) |
| host a server | [Hosting guide](apps/sixm-server/HOSTING.md), with `sixm-server-p11.zip` from [Releases](https://github.com/traidy2222/sixm/releases/latest) |
| make mods | [Your first resource](docs/modding/README.md), [script reference](docs/modding/reference.md), [recipes](docs/modding/recipes.md), [porting a FiveM script](docs/modding/fivem.md) |
| work on SixM | [Contributing](CONTRIBUTING.md), [architecture](docs/dev/architecture.md), [building](docs/dev/building.md), [code map](docs/dev/code-map.md) |

**[All guides on one page](docs/README.md)**

## Licence

SixM is [GPL-3.0-or-later](LICENSE). Some of it is ported from [GotTwoApples](https://github.com/TideOPL/GotTwoApples) by TideOPL. All [third-party notices](docs/dev/attribution.md).
