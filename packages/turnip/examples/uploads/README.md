# uploads

A file upload service.

- `multipart/form-data` read as it arrives; a large part goes to a temporary file, not to memory.
- Limits: the body (`#[body_limit]`), a part (`multipart.max_part_bytes`), and the store (`put_stream`).
- The type is judged from the content (`mime.sniff`), and only PNG, JPEG, GIF, PDF, and plain text are kept.
- Files are stored under generated ids in `LocalStorage`; the client's file name is only a label, cleaned of paths
  and control characters, and a download is always an attachment.
- Downloads answer `Range`.

```sh
cd packages/turnip/examples/uploads
carrot run .      # stores in ./uploads; open http://127.0.0.1:8080
carrot test .
```

```sh
echo 'hello, upload' > notes.txt
curl -i -F 'file=@notes.txt' http://127.0.0.1:8080/files          # 201 {"id":...}
curl -i -r 0-4 http://127.0.0.1:8080/files/<id>                   # 206
curl http://127.0.0.1:8080/files/<id>/info
curl -i -X DELETE http://127.0.0.1:8080/files/<id>
printf '<html>' > page.png && curl -i -F 'file=@page.png' http://127.0.0.1:8080/files   # 415
```

There are no accounts here: anyone who can reach the port can upload. Put `Authenticate` and a rate limit in front
before exposing it.
