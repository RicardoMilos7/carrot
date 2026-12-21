# MIME email and SMTP

`use email` to build MIME messages and explicitly submit them to an SMTP
server. A successful `send` means acceptance by the configured SMTP peer,
not delivery. Retrying after a connection failure is an application decision;
the peer may already have accepted the message.

- `Mailbox.parse` accepts modern single RFC 5322 mailboxes, including
  multiple quoted display-name words, nested comments, and SMTP IPv4/IPv6
  address literals. Quoted and UTF-8 local parts are supported; sending
  UTF-8 locals requires SMTPUTF8. Comment text is not copied into the envelope
  or headers. Use `parse_address_list` to parse a list with group labels,
  including empty groups. Only mailbox members can be SMTP recipients.
  Obsolete source routes, raw folded lines, and automatic Unicode-to-IDNA
  domain conversion are not supported. See RFC
  [5322 §3.4](https://www.rfc-editor.org/rfc/rfc5322.html#section-3.4) and
  [5321 §4.1.3](https://www.rfc-editor.org/rfc/rfc5321.html#section-4.1.3).
- `Message.new` starts with plain text and a subject. Add HTML, binary files,
  or inline content IDs using typed methods, then call `encode` for MIME
  text or `Smtp.send` for SMTP. The envelope contains Bcc recipients, but
  the message headers never do. Header line breaks supplied by callers are
  refused; generated headers use RFC 2047 encoded words and RFC 2231
  filenames. Body transfers use base64 and CRLF.
- Use `MessageId.parse` with `set_message_id`, `set_in_reply_to` and
  `add_reference` to set standard threading headers. Generate globally
  unique IDs in your application, and append References in ancestry order.
  `add_reply_to` sets the reply address without changing delivery recipients.
- Production connections use verified implicit TLS (`connect_tls`) or
  mandatory `connect_starttls`, with EHLO repeated after the upgrade. There
  is no STARTTLS downgrade and no authentication on plaintext.
  `authenticate` provides PLAIN, LOGIN and XOAUTH2. OAuth token acquisition
  is outside the package. SMTPUTF8 and PIPELINING are used only when the
  peer advertises them.
- `TestServer` is an explicit single-connection in-process loopback fixture,
  keeps only bounded mail in memory, and never relays. `connect_loopback`
  is for this kind of fixture, never for a production SMTP service.

Run mailbox validation, MIME/header and Bcc checks, both SMTP transaction
paths, framing, dot transparency and real TLS authentication fixtures with:

```sh
carrot test --offline --lib packages/email
```
