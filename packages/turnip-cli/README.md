# turnip command line

`turnip` creates, runs, and inspects [turnip](../turnip) applications (spec/turnip.md, TN21). It is written in Carrot.

From the root of a Carrot checkout, with a matching compiler:

```sh
CARROT_PACKAGES="$PWD/packages" carrot install --path packages/turnip-cli --offline
turnip --help
```

The compiler the commands run is `carrot` on the `PATH`, or the one `CARROT` names.

## Commands

| Command | What it does |
|---|---|
| `turnip new <name> [--template api\|web\|minimal]` | A project that builds and passes its own tests; `--force` writes into a directory that has files. |
| `turnip dev [-p PORT] [--release] [-- ARGS]` | Builds, runs, and watches sources, settings, templates, and files. The running program keeps serving until the next build succeeds. Ctrl+C stops it. `--exit-on-stdin-close` also stops when standard input ends. |
| `turnip routes [--json]` | Method, path, handler, name, guards, and layers of every route. |
| `turnip openapi [--out FILE] [--check FILE]` | The OpenAPI document; `--check` fails with the difference when the committed file is stale. |
| `turnip make controller\|service\|job\|migration\|layer\|test <Name>` | New files, registered in `src/main.ct`. Existing files are kept unless `--force`. |
| `turnip migrate [up\|down\|status\|reset\|verify\|schema\|new <name>]` | db's migration commands, on the database the application names with `Migrations`. |
| `turnip config` | The settings in effect and their sources, secrets masked. |
| `turnip build [-o FILE]` | An optimized executable. |
| `turnip key` | A random 32-byte application key. |
| `turnip doctor` | Whether the compiler, the project files, and a check of the project are in order. |
| `turnip completions bash\|zsh\|fish\|powershell` | A completion script. |

## How the commands ask an application

`routes`, `openapi`, `config`, and `migrate` build the project and run it with the environment variable `TURNIP_CLI`
set to the question. `App.run` then prints the answer and returns without listening. The variable is read from the
process environment only: `.env`, `turnip.toml`, code settings, and requests cannot set it, so nothing a client sends
can put a running server into this mode. `turnip dev` removes it from the program it starts. Do not set it in a
deployment.

`turnip migrate` needs the application to provide a `Migrations` service (see `turnip.Migrations`). `turnip config`
shows settings from environment variables for the keys it knows.
