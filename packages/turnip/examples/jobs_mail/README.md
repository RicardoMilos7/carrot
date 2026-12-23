# jobs_mail

Work outside the request.

- A sign-up pushes a `Job` (`SendWelcome`, five attempts, one per address) that sends a mail through `Mailer`.
- An `#[on_event]` service keeps an audit log.
- A `#[scheduled]` method sends a daily digest.
- `/stats` is cached with `Cache.remember` and forgotten when somebody signs up.

In `dev` the mail is written to the log, in `test` it is kept in memory. A release build must set `mail.transport`
(`smtp` with `TURNIP_MAIL__HOST` and so on). Jobs and subscribers are in memory and are lost on restart; `sql_jobs`
or a Redis store keeps jobs. A job can run more than once, so make it safe to repeat.

```sh
cd packages/turnip/examples/jobs_mail
carrot run .
carrot test .
```

```sh
curl -i -H 'Content-Type: application/json' -d '{"email":"ada@example.test","name":"Ada"}' \
     http://127.0.0.1:8080/signups                                   # 202; the mail appears in the log
curl http://127.0.0.1:8080/stats
curl -i -H 'Content-Type: application/json' -d '{"email":"ada@example.test","name":"Ada"}' \
     http://127.0.0.1:8080/signups                                   # 409
```
