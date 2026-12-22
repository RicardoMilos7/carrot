# blog

A server-rendered site.

- Views with a layout (`src/views`), embedded in the program, and a stylesheet at a fingerprinted address (`asset`).
- Sign-up and sign-in with Argon2id (`PasswordHasher`), throttled (`LoginThrottle`), in a server-side session.
- CSRF on every form (`{{ csrf_field }}`), flash messages, and the typed input kept after a failed validation.
- Authorization: only the author sees the edit form, changes, or deletes a post (403 otherwise).
- A small layer that sends a browser that must sign in to `/login` instead of a 401 page.

## Run

```sh
cd packages/turnip/examples/blog
carrot run .        # turnip.toml names blog.db; open http://127.0.0.1:8080
carrot test .
```

Sessions are in memory, so a restart signs everybody out; `SqlSessionStore` keeps them. The session cookie is
`__Host-session` and `Secure`, which browsers accept on `localhost`; behind a real host, serve it over HTTPS.

A form post needs the token that its page put in the form:

```sh
curl -c jar -b jar http://127.0.0.1:8080/signup -o signup.html
token=$(sed -n 's/.*name="_csrf" value="\([^"]*\)".*/\1/p' signup.html | head -1)
curl -i -c jar -b jar -d "_csrf=$token&username=ada&password=correct+horse&confirm=correct+horse" \
     http://127.0.0.1:8080/signup                                  # 303 to /
curl -i -b jar -d 'title=x&body=y' http://127.0.0.1:8080/posts    # 403: no token
```
