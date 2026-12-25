; Native 64-bit Windows. Only real consoles get UTF-16. Redirections are raw
; byte streams, regardless of CRT mode or the console's current code page.
declare i64 @GetStdHandle(i32)
declare i32 @GetConsoleMode(i64, ptr)
declare i32 @WriteConsoleW(i64, ptr, i32, ptr, ptr)
declare i32 @WriteFile(i64, ptr, i32, ptr, ptr)
declare i32 @MultiByteToWideChar(i32, i32, ptr, i32, ptr, i32)
declare i32 @GetLastError()

; Trim only an incomplete trailing UTF-8 scalar, never more than three bytes.
; Complete but invalid byte sequences are left for the decoder to reject.
define i64 @carrot_rt_utf8_prefix(ptr %data, i64 %n) {
entry:
  br label %scan
scan:
  %at = phi i64 [ %n, %entry ], [ %prev, %continuation ]
  %back = sub i64 %n, %at
  %end = icmp eq i64 %at, 0
  %limit = icmp eq i64 %back, 3
  %stop = or i1 %limit, %end
  br i1 %stop, label %all, label %read
read:
  %prev = sub i64 %at, 1
  %p = getelementptr i8, ptr %data, i64 %prev
  %b = load i8, ptr %p
  %class = and i8 %b, -64
  %cont = icmp eq i8 %class, -128
  br i1 %cont, label %continuation, label %lead
continuation:
  br label %scan
lead:
  %ge2 = icmp uge i8 %b, -62
  %ge3 = icmp uge i8 %b, -32
  %ge4 = icmp uge i8 %b, -16
  %bad = icmp ugt i8 %b, -12
  %w2 = select i1 %ge2, i64 2, i64 1
  %w3 = select i1 %ge3, i64 3, i64 %w2
  %w4 = select i1 %ge4, i64 4, i64 %w3
  %width = select i1 %bad, i64 1, i64 %w4
  %have = sub i64 %n, %prev
  %short = icmp ult i64 %have, %width
  %result = select i1 %short, i64 %prev, i64 %n
  ret i64 %result
all:
  ret i64 %n
}

define i32 @carrot_rt_write_progress(i32 %fd, ptr %data, i64 %length, ptr %accepted) {
entry:
  store i64 0, ptr %accepted
  %count = alloca i32, align 4
  %wide = alloca [1024 x i16], align 2
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %done, label %open
open:
  %id = sub i32 -10, %fd
  %h = call i64 @GetStdHandle(i32 %id)
  %mode = call i32 @GetConsoleMode(i64 %h, ptr %count)
  %console = icmp ne i32 %mode, 0
  br i1 %console, label %convert, label %file
file:
  %pos = phi i64 [ 0, %open ], [ %next, %file.advance ]
  %remaining = sub i64 %length, %pos
  %large = icmp ugt i64 %remaining, 1073741824
  %take64 = select i1 %large, i64 1073741824, i64 %remaining
  %take = trunc i64 %take64 to i32
  %ptr = getelementptr i8, ptr %data, i64 %pos
  %ok = call i32 @WriteFile(i64 %h, ptr %ptr, i32 %take, ptr %count, ptr null)
  %failed = icmp eq i32 %ok, 0
  br i1 %failed, label %os.error, label %file.check
file.check:
  %bytes = load i32, ptr %count
  %stalled = icmp eq i32 %bytes, 0
  br i1 %stalled, label %no.progress, label %file.advance
file.advance:
  %bytes64 = zext i32 %bytes to i64
  %next = add i64 %pos, %bytes64
  store i64 %next, ptr %accepted
  %finished = icmp eq i64 %next, %length
  br i1 %finished, label %done, label %file
convert:
  %offset = phi i64 [ 0, %open ], [ %consumed, %console.advance ]
  %left = sub i64 %length, %offset
  %source = getelementptr i8, ptr %data, i64 %offset
  %more = icmp ugt i64 %left, 1024
  br i1 %more, label %boundary, label %decode
boundary:
  %prefix = call i64 @carrot_rt_utf8_prefix(ptr %source, i64 1024)
  br label %decode
decode:
  %chunk64 = phi i64 [ %left, %convert ], [ %prefix, %boundary ]
  %chunk = trunc i64 %chunk64 to i32
  ; Explicit byte counts preserve embedded NUL. On a console a byte slice
  ; that is not UTF-8 reports ERROR_NO_UNICODE_TRANSLATION; redirected writes
  ; never take this path. No replacement, locale or global code page change.
  %units = call i32 @MultiByteToWideChar(i32 65001, i32 8, ptr %source, i32 %chunk, ptr %wide, i32 1024)
  %invalid = icmp eq i32 %units, 0
  br i1 %invalid, label %os.error, label %console.write
console.write:
  %sent = phi i32 [ 0, %decode ], [ %advanced, %short.done ]
  %chars = getelementptr i16, ptr %wide, i32 %sent
  %wanted = sub i32 %units, %sent
  %wrote = call i32 @WriteConsoleW(i64 %h, ptr %chars, i32 %wanted, ptr %count, ptr null)
  %err = icmp eq i32 %wrote, 0
  br i1 %err, label %os.error, label %console.progress
console.progress:
  %actual = load i32, ptr %count
  %zero = icmp eq i32 %actual, 0
  br i1 %zero, label %no.progress, label %console.check
console.check:
  %advanced = add i32 %sent, %actual
  %complete = icmp eq i32 %advanced, %units
  br i1 %complete, label %console.advance, label %short.scan
short.scan:
  ; Only on a short console write: map the accepted UTF-16 prefix back to
  ; the already validated UTF-8 input. Never replay a partly written scalar.
  %byte = phi i64 [ 0, %console.check ], [ %next.byte, %short.step ]
  %unit = phi i32 [ 0, %console.check ], [ %next.unit, %short.step ]
  %p8 = getelementptr i8, ptr %source, i64 %byte
  %lead = load i8, ptr %p8
  %two = icmp uge i8 %lead, -64
  %three = icmp uge i8 %lead, -32
  %four = icmp uge i8 %lead, -16
  %n2 = select i1 %two, i64 2, i64 1
  %n3 = select i1 %three, i64 3, i64 %n2
  %size = select i1 %four, i64 4, i64 %n3
  %n16 = select i1 %four, i32 2, i32 1
  %next.byte = add i64 %byte, %size
  %next.unit = add i32 %unit, %n16
  %mapped = icmp uge i32 %next.unit, %advanced
  br i1 %mapped, label %short.done, label %short.step
short.step:
  br label %short.scan
short.done:
  %partial = add i64 %offset, %next.byte
  store i64 %partial, ptr %accepted
  br label %console.write
console.advance:
  %consumed = add i64 %offset, %chunk64
  store i64 %consumed, ptr %accepted
  %end = icmp eq i64 %consumed, %length
  br i1 %end, label %done, label %convert
os.error:
  %code = call i32 @GetLastError()
  %unset = icmp eq i32 %code, 0
  %status = select i1 %unset, i32 29, i32 %code
  ret i32 %status
no.progress:
  ret i32 29 ; ERROR_WRITE_FAULT
done:
  ret i32 0
}
