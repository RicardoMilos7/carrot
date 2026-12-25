; Avoid a process-wide SIGPIPE change (including when linked into a foreign
; process). Block SIGPIPE just on the thread doing the physical write.
declare i32 @pthread_sigmask(i32, ptr, ptr)
declare i32 @sigpending(ptr)
declare i32 @sigwait(ptr, ptr)
declare ptr @ERRNO@()
declare i64 @write(i32, ptr, i64)

define i32 @carrot_rt_write_progress(i32 %fd, ptr %data, i64 %length, ptr %accepted) {
entry:
  store i64 0, ptr %accepted
  %set = alloca [128 x i8], align 16
  %old = alloca [128 x i8], align 16
  %pending = alloca [128 x i8], align 16
  %signum = alloca i32, align 4
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %done, label %mask
mask:
  ; Every supported native Unix ABI is little-endian and numbers signal bits
  ; from one. Darwin implements the sigset manipulation macros inline; do not
  ; import nonportable sigemptyset/sigaddset/sigismember symbols.
  store [128 x i8] zeroinitializer, ptr %set
  store i32 4096, ptr %set
  %masked = call i32 @pthread_sigmask(i32 @BLOCK@, ptr %set, ptr %old)
  %ok = icmp eq i32 %masked, 0
  br i1 %ok, label %start, label %mask.error
mask.error:
  ret i32 %masked
start:
  ; If the caller already blocked SIGPIPE it owns any pending signal.
  %old.bits = load i32, ptr %old
  %blocked = and i32 %old.bits, 4096
  %errno = call ptr @ERRNO@()
  br label %loop
loop:
  %pos = phi i64 [ 0, %start ], [ %next, %progress ], [ %pos, %interrupted ]
  %left = sub i64 %length, %pos
  %large = icmp ugt i64 %left, 1073741824
  %n = select i1 %large, i64 1073741824, i64 %left
  %p = getelementptr i8, ptr %data, i64 %pos
  %written = call i64 @write(i32 %fd, ptr %p, i64 %n)
  %positive = icmp sgt i64 %written, 0
  br i1 %positive, label %progress, label %failure
progress:
  %next = add i64 %pos, %written
  store i64 %next, ptr %accepted
  %all = icmp eq i64 %next, %length
  br i1 %all, label %restore, label %loop
failure:
  %raw = load i32, ptr %errno
  %zero = icmp eq i64 %written, 0
  %code = select i1 %zero, i32 5, i32 %raw ; no progress: EIO
  %eintr = icmp eq i32 %code, 4
  br i1 %eintr, label %interrupted, label %pipe
interrupted:
  br label %loop
pipe:
  %epipe = icmp eq i32 %code, 32
  %ours = icmp eq i32 %blocked, 0
  %drain = and i1 %epipe, %ours
  br i1 %drain, label %check, label %restore
check:
  ; An ignored SIGPIPE is not queued. Do not wait for a nonexistent signal.
  store i32 0, ptr %pending
  call i32 @sigpending(ptr %pending)
  %pending.bits = load i32, ptr %pending
  %member = and i32 %pending.bits, 4096
  %exists = icmp ne i32 %member, 0
  br i1 %exists, label %consume, label %restore
consume:
  %wait = call i32 @sigwait(ptr %set, ptr %signum)
  %again = icmp eq i32 %wait, 4
  br i1 %again, label %consume, label %restore
restore:
  %result = phi i32 [ 0, %progress ], [ %code, %pipe ], [ %code, %check ], [ %code, %consume ]
  %restored = call i32 @pthread_sigmask(i32 @SETMASK@, ptr %old, ptr null)
  %success = icmp eq i32 %result, 0
  %status = select i1 %success, i32 %restored, i32 %result
  ret i32 %status
done:
  ret i32 0
}
