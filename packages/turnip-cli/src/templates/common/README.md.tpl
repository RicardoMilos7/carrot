# __NAME__

A [turnip](https://ricardomilos7.github.io/carrot/) application.

```sh
turnip dev          # build, run, and restart on every change
turnip routes       # every route and its handler
turnip config       # the settings in effect and where they come from
carrot test .       # the tests
turnip build        # an optimized executable
```

Settings come from `turnip.toml`, `turnip.<profile>.toml`, `.env`, and `TURNIP_*` variables, later winning.
`turnip make controller|service|job|migration|layer|test <Name>` adds code.
