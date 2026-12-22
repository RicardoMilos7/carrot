# hello

The smallest turnip application: a controller, a function route, and a service shared between them (`src/main.ct`).

```sh
carrot run packages/turnip/examples/hello      # listens on 127.0.0.1:8080
carrot test packages/turnip/examples/hello
```

```sh
curl http://127.0.0.1:8080/
curl http://127.0.0.1:8080/users/0
curl -i http://127.0.0.1:8080/users/9          # 404 as Problem Details
curl -H 'Content-Type: application/json' -d '{"name":"Grace"}' http://127.0.0.1:8080/users
```
