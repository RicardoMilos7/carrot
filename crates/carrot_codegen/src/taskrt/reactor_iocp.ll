; The reactor for Windows (spec/io.md, IO2): one I/O completion port carries everything the reactor thread waits
; for. A socket wait is an `IOCTL_AFD_POLL` request on the Winsock driver (`\Device\Afd`), so the system completes a
; packet on the port when the socket is ready: registering a wait is one system call, waking costs nothing per other
; socket, and there is no limit on how many waits are pending. A finished helper call and a new timer are packets
; posted to the same port. A wait record (`Wait` in `std/src/reactor.ct`) is read through two fixed offsets: 0 is
; `next` (the runtime's result chain) and 24 is `kind` (1 ready, 2 completed).
;
; Socket descriptors and handles are `i64`: `SOCKET` is pointer-sized on 64-bit Windows. The `Nt` functions come from
; `ntdll.dll`, which every process already has, so they are looked up at run time and no import library is needed.

declare ptr @calloc(i64, i64)
declare void @free(ptr)
declare void @abort()
declare i64 @CreateIoCompletionPort(i64, i64, i64, i32)
declare i32 @PostQueuedCompletionStatus(i64, i32, i64, ptr)
declare i32 @GetQueuedCompletionStatusEx(i64, ptr, i32, ptr, i32, i32)
declare i32 @SetFileCompletionNotificationModes(i64, i8)
declare ptr @GetModuleHandleA(ptr)
declare ptr @GetProcAddress(ptr, ptr)
declare i32 @WSAIoctl(i64, i32, ptr, i32, ptr, i32, ptr, ptr, ptr)
declare void @WSASetLastError(i32)
declare ptr @CreateThread(ptr, i64, ptr, ptr, i32, ptr)
declare i32 @CloseHandle(ptr)
declare i32 @WSAStartup(i32, ptr)
declare void @InitializeSRWLock(ptr)
declare void @AcquireSRWLockExclusive(ptr)
declare void @ReleaseSRWLockExclusive(ptr)
declare void @InitializeConditionVariable(ptr)
declare i32 @SleepConditionVariableSRW(ptr, ptr, i32, i32)
declare void @WakeConditionVariable(ptr)
declare i32 @GetActiveProcessorCount(i16)

%Reactor = type {
  i64,    ; completion port
  i64,    ; the AFD device handle the socket polls are made on
  ptr,    ; pending polls: a chained hash table by socket, `%Poll` chains
  ptr,    ; table lock (SRW)
  ptr,    ; NtDeviceIoControlFile
  ptr,    ; NtCancelIoFileEx
  ptr,    ; RtlNtStatusToDosError
  ptr,    ; job-queue lock (SRW)
  ptr,    ; job-queue condition variable
  ptr,    ; job queue head
  ptr,    ; job queue tail
  i32     ; whether the helper threads were started
}

; One pending socket poll. The system writes `status` and the poll block until the completion is dequeued, so the
; record is freed only then, also after the wait was given up.
%Poll = type {
  ptr,    ; next in the hash chain
  i64,    ; socket
  ptr,    ; wait record, null once the wait was given up
  i64,    ; IO_STATUS_BLOCK.Status
  i64,    ; IO_STATUS_BLOCK.Information
  i64,    ; AFD_POLL_INFO.Timeout
  i32,    ; AFD_POLL_INFO.NumberOfHandles
  i32,    ; AFD_POLL_INFO.Exclusive
  i64,    ; AFD_POLL_INFO.Handles[0].Handle
  i32,    ; .Events
  i32     ; .Status
}

%Job = type {
  ptr,    ; next job
  ptr,    ; the closure's code
  ptr,    ; the closure's record
  ptr,    ; the wait record to complete
  ptr     ; the reactor to complete it on
}

@carrot.afd.ntdll = private constant [10 x i8] c"ntdll.dll\00"
@carrot.afd.create = private constant [13 x i8] c"NtCreateFile\00"
@carrot.afd.ioctl = private constant [22 x i8] c"NtDeviceIoControlFile\00"
@carrot.afd.cancel = private constant [17 x i8] c"NtCancelIoFileEx\00"
@carrot.afd.toerr = private constant [22 x i8] c"RtlNtStatusToDosError\00"
; L"\Device\Afd\Carrot"
@carrot.afd.name = private constant [18 x i16] [i16 92, i16 68, i16 101, i16 118, i16 105, i16 99, i16 101, i16 92, i16 65, i16 102, i16 100, i16 92, i16 67, i16 97, i16 114, i16 114, i16 111, i16 116], align 2

define ptr @carrot_rt_io_new() {
entry:
  ; Winsock, so a socket call made before `carrot_rt_net_socket` still works.
  %wsa = alloca [512 x i8], align 8
  %ws = call i32 @WSAStartup(i32 514, ptr %wsa)
  %r = call ptr @calloc(i64 1, i64 96)
  ; The completion port: INVALID_HANDLE_VALUE (-1) creates a new one with no file handle.
  %iocp = call i64 @CreateIoCompletionPort(i64 -1, i64 0, i64 0, i32 1)
  %at0 = getelementptr %Reactor, ptr %r, i32 0, i32 0
  store i64 %iocp, ptr %at0
  %ntdll = call ptr @GetModuleHandleA(ptr @carrot.afd.ntdll)
  %create = call ptr @GetProcAddress(ptr %ntdll, ptr @carrot.afd.create)
  %ioctl = call ptr @GetProcAddress(ptr %ntdll, ptr @carrot.afd.ioctl)
  %cancel = call ptr @GetProcAddress(ptr %ntdll, ptr @carrot.afd.cancel)
  %toerr = call ptr @GetProcAddress(ptr %ntdll, ptr @carrot.afd.toerr)
  %at4 = getelementptr %Reactor, ptr %r, i32 0, i32 4
  store ptr %ioctl, ptr %at4
  %at5 = getelementptr %Reactor, ptr %r, i32 0, i32 5
  store ptr %cancel, ptr %at5
  %at6 = getelementptr %Reactor, ptr %r, i32 0, i32 6
  store ptr %toerr, ptr %at6
  ; The AFD device: `NtCreateFile` with an `OBJECT_ATTRIBUTES` (48 bytes) naming it through a `UNICODE_STRING`.
  %name = alloca { i16, i16, i32, ptr }, align 8
  %name_len = getelementptr { i16, i16, i32, ptr }, ptr %name, i32 0, i32 0
  store i16 36, ptr %name_len
  %name_max = getelementptr { i16, i16, i32, ptr }, ptr %name, i32 0, i32 1
  store i16 36, ptr %name_max
  %name_pad = getelementptr { i16, i16, i32, ptr }, ptr %name, i32 0, i32 2
  store i32 0, ptr %name_pad
  %name_buf = getelementptr { i16, i16, i32, ptr }, ptr %name, i32 0, i32 3
  store ptr @carrot.afd.name, ptr %name_buf
  %attrs = alloca { i64, ptr, ptr, i64, ptr, ptr }, align 8
  store { i64, ptr, ptr, i64, ptr, ptr } zeroinitializer, ptr %attrs
  store i64 48, ptr %attrs
  %attrs_name = getelementptr { i64, ptr, ptr, i64, ptr, ptr }, ptr %attrs, i32 0, i32 2
  store ptr %name, ptr %attrs_name
  %handle = alloca i64, align 8
  %iosb = alloca [2 x i64], align 8
  ; SYNCHRONIZE, share read and write, FILE_OPEN, overlapped (no synchronous option).
  %opened = call i32 %create(ptr %handle, i32 1048576, ptr %attrs, ptr %iosb, ptr null, i32 0, i32 3, i32 1, i32 0, ptr null, i32 0)
  %failed = icmp slt i32 %opened, 0
  br i1 %failed, label %fail, label %ok
fail:
  call void @abort()
  unreachable
ok:
  %afd = load i64, ptr %handle
  %at1 = getelementptr %Reactor, ptr %r, i32 0, i32 1
  store i64 %afd, ptr %at1
  %bound = call i64 @CreateIoCompletionPort(i64 %afd, i64 %iocp, i64 0, i32 0)
  ; FILE_SKIP_SET_EVENT_ON_HANDLE: nothing waits on the device handle itself.
  %modes = call i32 @SetFileCompletionNotificationModes(i64 %afd, i8 2)
  ; 16384 chains; the pages are only touched when used.
  %table = call ptr @calloc(i64 16384, i64 8)
  %at2 = getelementptr %Reactor, ptr %r, i32 0, i32 2
  store ptr %table, ptr %at2
  %tlock = call ptr @calloc(i64 1, i64 16)
  call void @InitializeSRWLock(ptr %tlock)
  %at3 = getelementptr %Reactor, ptr %r, i32 0, i32 3
  store ptr %tlock, ptr %at3
  %jlock = call ptr @calloc(i64 1, i64 16)
  call void @InitializeSRWLock(ptr %jlock)
  %jcv = call ptr @calloc(i64 1, i64 16)
  call void @InitializeConditionVariable(ptr %jcv)
  %at7 = getelementptr %Reactor, ptr %r, i32 0, i32 7
  store ptr %jlock, ptr %at7
  %at8 = getelementptr %Reactor, ptr %r, i32 0, i32 8
  store ptr %jcv, ptr %at8
  ret ptr %r
}

; The head of the hash chain of socket `fd`. Socket values are multiples of 4.
define private ptr @carrot.afd.chain(ptr %io, i64 %fd) {
entry:
  %table_at = getelementptr %Reactor, ptr %io, i32 0, i32 2
  %table = load ptr, ptr %table_at
  %word = lshr i64 %fd, 2
  %index = and i64 %word, 16383
  %head = getelementptr ptr, ptr %table, i64 %index
  ret ptr %head
}

; Unlinks and returns the poll of `fd` that has a wait, or null. The table lock must be held.
define private ptr @carrot.afd.take(ptr %io, i64 %fd) {
entry:
  %head = call ptr @carrot.afd.chain(ptr %io, i64 %fd)
  br label %step
step:
  %link = phi ptr [ %head, %entry ], [ %next_link, %advance ]
  %poll = load ptr, ptr %link
  %end = icmp eq ptr %poll, null
  br i1 %end, label %none, label %look
look:
  %fd_at = getelementptr %Poll, ptr %poll, i32 0, i32 1
  %have = load i64, ptr %fd_at
  %same = icmp eq i64 %have, %fd
  br i1 %same, label %found, label %advance
advance:
  %next_link = getelementptr %Poll, ptr %poll, i32 0, i32 0
  br label %step
found:
  %next_at = getelementptr %Poll, ptr %poll, i32 0, i32 0
  %next = load ptr, ptr %next_at
  store ptr %next, ptr %link
  ret ptr %poll
none:
  ret ptr null
}

; Gives up the pending poll of `fd`, if there is one: its completion still arrives, finds no wait, and frees it. The
; table lock must be held.
define private void @carrot.afd.give_up(ptr %io, i64 %fd) {
entry:
  %poll = call ptr @carrot.afd.take(ptr %io, i64 %fd)
  %none = icmp eq ptr %poll, null
  br i1 %none, label %done, label %cancel
cancel:
  %wait_at = getelementptr %Poll, ptr %poll, i32 0, i32 2
  store ptr null, ptr %wait_at
  %cancel_at = getelementptr %Reactor, ptr %io, i32 0, i32 5
  %cancel_fn = load ptr, ptr %cancel_at
  %afd_at = getelementptr %Reactor, ptr %io, i32 0, i32 1
  %afd = load i64, ptr %afd_at
  %status_at = getelementptr %Poll, ptr %poll, i32 0, i32 3
  %cancel_iosb = alloca [2 x i64], align 8
  %ignored = call i32 %cancel_fn(i64 %afd, ptr %status_at, ptr %cancel_iosb)
  br label %done
done:
  ret void
}

define i32 @carrot_rt_io_watch(ptr %io, i64 %fd, i32 %events, ptr %wait) {
entry:
  ; The base socket (`SIO_BASE_HANDLE`): a layered provider's socket is not one AFD knows. Anything that is not a
  ; socket fails here, with `WSAENOTSOCK` as the last error.
  %base = alloca i64, align 8
  %returned = alloca i32, align 4
  %ioc = call i32 @WSAIoctl(i64 %fd, i32 1207959586, ptr null, i32 0, ptr %base, i32 8, ptr %returned, ptr null, ptr null)
  %not_socket = icmp ne i32 %ioc, 0
  br i1 %not_socket, label %bad, label %make
bad:
  ret i32 -1
make:
  %poll = call ptr @calloc(i64 1, i64 72)
  %fd_at = getelementptr %Poll, ptr %poll, i32 0, i32 1
  store i64 %fd, ptr %fd_at
  %wait_at = getelementptr %Poll, ptr %poll, i32 0, i32 2
  store ptr %wait, ptr %wait_at
  %status_at = getelementptr %Poll, ptr %poll, i32 0, i32 3
  store i64 259, ptr %status_at
  %timeout_at = getelementptr %Poll, ptr %poll, i32 0, i32 5
  store i64 9223372036854775807, ptr %timeout_at
  %count_at = getelementptr %Poll, ptr %poll, i32 0, i32 6
  store i32 1, ptr %count_at
  %handle_at = getelementptr %Poll, ptr %poll, i32 0, i32 8
  %base_value = load i64, ptr %base
  store i64 %base_value, ptr %handle_at
  ; Readable: RECEIVE | DISCONNECT | ABORT | LOCAL_CLOSE | ACCEPT. Writable: SEND | ABORT | LOCAL_CLOSE |
  ; CONNECT_FAIL.
  %read_bit = and i32 %events, 1
  %wants_read = icmp ne i32 %read_bit, 0
  %read_mask = select i1 %wants_read, i32 185, i32 0
  %write_bit = and i32 %events, 2
  %wants_write = icmp ne i32 %write_bit, 0
  %write_mask = select i1 %wants_write, i32 308, i32 0
  %mask = or i32 %read_mask, %write_mask
  %events_at = getelementptr %Poll, ptr %poll, i32 0, i32 9
  store i32 %mask, ptr %events_at
  %lock_at = getelementptr %Reactor, ptr %io, i32 0, i32 3
  %lock = load ptr, ptr %lock_at
  call void @AcquireSRWLockExclusive(ptr %lock)
  ; A second watch of a socket replaces the first.
  call void @carrot.afd.give_up(ptr %io, i64 %fd)
  %head = call ptr @carrot.afd.chain(ptr %io, i64 %fd)
  %first = load ptr, ptr %head
  %next_at = getelementptr %Poll, ptr %poll, i32 0, i32 0
  store ptr %first, ptr %next_at
  store ptr %poll, ptr %head
  %ioctl_at = getelementptr %Reactor, ptr %io, i32 0, i32 4
  %ioctl = load ptr, ptr %ioctl_at
  %afd_at = getelementptr %Reactor, ptr %io, i32 0, i32 1
  %afd = load i64, ptr %afd_at
  ; IOCTL_AFD_POLL, with the poll block as input and output and the record as the completion's context. The lock is
  ; held across the call, so a deadline that passes at once cannot give the record up before it is issued.
  %status = call i32 %ioctl(i64 %afd, ptr null, ptr null, ptr %poll, ptr %status_at, i32 73764, ptr %timeout_at, i32 32, ptr %timeout_at, i32 32)
  %refused = icmp slt i32 %status, 0
  br i1 %refused, label %undo, label %registered
registered:
  call void @ReleaseSRWLockExclusive(ptr %lock)
  ret i32 0
undo:
  %taken = call ptr @carrot.afd.take(ptr %io, i64 %fd)
  call void @ReleaseSRWLockExclusive(ptr %lock)
  call void @free(ptr %poll)
  %toerr_at = getelementptr %Reactor, ptr %io, i32 0, i32 6
  %toerr = load ptr, ptr %toerr_at
  %code = call i32 %toerr(i32 %status)
  call void @WSASetLastError(i32 %code)
  ret i32 -1
}

define void @carrot_rt_io_unwatch(ptr %io, i64 %fd) {
entry:
  %lock_at = getelementptr %Reactor, ptr %io, i32 0, i32 3
  %lock = load ptr, ptr %lock_at
  call void @AcquireSRWLockExclusive(ptr %lock)
  call void @carrot.afd.give_up(ptr %io, i64 %fd)
  call void @ReleaseSRWLockExclusive(ptr %lock)
  ret void
}

; Unlinks a completed poll from its chain (it is gone already when it was given up), and returns its wait record.
define private ptr @carrot.afd.complete(ptr %io, ptr %poll) {
entry:
  %lock_at = getelementptr %Reactor, ptr %io, i32 0, i32 3
  %lock = load ptr, ptr %lock_at
  call void @AcquireSRWLockExclusive(ptr %lock)
  %fd_at = getelementptr %Poll, ptr %poll, i32 0, i32 1
  %fd = load i64, ptr %fd_at
  %head = call ptr @carrot.afd.chain(ptr %io, i64 %fd)
  br label %step
step:
  %link = phi ptr [ %head, %entry ], [ %next_link, %advance ]
  %have = load ptr, ptr %link
  %end = icmp eq ptr %have, null
  br i1 %end, label %done, label %look
look:
  %same = icmp eq ptr %have, %poll
  br i1 %same, label %found, label %advance
advance:
  %next_link = getelementptr %Poll, ptr %have, i32 0, i32 0
  br label %step
found:
  %next_at = getelementptr %Poll, ptr %poll, i32 0, i32 0
  %next = load ptr, ptr %next_at
  store ptr %next, ptr %link
  br label %done
done:
  %wait_at = getelementptr %Poll, ptr %poll, i32 0, i32 2
  %wait = load ptr, ptr %wait_at
  call void @ReleaseSRWLockExclusive(ptr %lock)
  call void @free(ptr %poll)
  ret ptr %wait
}

define ptr @carrot_rt_io_poll(ptr %io, i64 %timeout_ms) {
entry:
  ; 128 `OVERLAPPED_ENTRY`: completion key, overlapped pointer, internal, byte count.
  %entries = alloca [512 x i64], align 8
  %count = alloca i32, align 4
  store i32 0, ptr %count
  %head = alloca ptr, align 8
  store ptr null, ptr %head
  %iocp_at = getelementptr %Reactor, ptr %io, i32 0, i32 0
  %iocp = load i64, ptr %iocp_at
  %timeout = trunc i64 %timeout_ms to i32
  %ok = call i32 @GetQueuedCompletionStatusEx(i64 %iocp, ptr %entries, i32 128, ptr %count, i32 %timeout, i32 0)
  %nothing = icmp eq i32 %ok, 0
  br i1 %nothing, label %done, label %some
some:
  %n32 = load i32, ptr %count
  %n = zext i32 %n32 to i64
  br label %collect
collect:
  %i = phi i64 [ 0, %some ], [ %next_i, %advance ]
  %more = icmp ult i64 %i, %n
  br i1 %more, label %entry_at, label %done
entry_at:
  %offset = mul i64 %i, 32
  %at = getelementptr i8, ptr %entries, i64 %offset
  %key = load i64, ptr %at
  %context_at = getelementptr i8, ptr %at, i64 8
  %context = load ptr, ptr %context_at
  switch i64 %key, label %socket [
    i64 1, label %advance
    i64 2, label %helper
  ]
socket:
  %wait = call ptr @carrot.afd.complete(ptr %io, ptr %context)
  %gone = icmp eq ptr %wait, null
  br i1 %gone, label %advance, label %ready
ready:
  %old = load ptr, ptr %head
  store ptr %old, ptr %wait
  %kind = getelementptr i8, ptr %wait, i64 24
  store i32 1, ptr %kind
  store ptr %wait, ptr %head
  br label %advance
helper:
  %prev = load ptr, ptr %head
  store ptr %prev, ptr %context
  %ckind = getelementptr i8, ptr %context, i64 24
  store i32 2, ptr %ckind
  store ptr %context, ptr %head
  br label %advance
advance:
  %next_i = add i64 %i, 1
  br label %collect
done:
  %result = load ptr, ptr %head
  ret ptr %result
}

define void @carrot_rt_io_wake(ptr %io) {
entry:
  %iocp_at = getelementptr %Reactor, ptr %io, i32 0, i32 0
  %iocp = load i64, ptr %iocp_at
  %posted = call i32 @PostQueuedCompletionStatus(i64 %iocp, i32 0, i64 1, ptr null)
  ret void
}

; ---- the helper pool ---------------------------------------------------------------------------------------------

define void @carrot_rt_pool_submit(ptr %io, ptr %wait, ptr %code, ptr %env) {
entry:
  %job = call ptr @calloc(i64 1, i64 40)
  %codep = getelementptr i8, ptr %job, i64 8
  store ptr %code, ptr %codep
  %envp = getelementptr i8, ptr %job, i64 16
  store ptr %env, ptr %envp
  %waitp = getelementptr i8, ptr %job, i64 24
  store ptr %wait, ptr %waitp
  %iop = getelementptr i8, ptr %job, i64 32
  store ptr %io, ptr %iop
  %lock_at = getelementptr %Reactor, ptr %io, i32 0, i32 7
  %lock = load ptr, ptr %lock_at
  call void @AcquireSRWLockExclusive(ptr %lock)
  %started_at = getelementptr %Reactor, ptr %io, i32 0, i32 11
  %started = load i32, ptr %started_at
  %need = icmp eq i32 %started, 0
  br i1 %need, label %start, label %enqueue
start:
  store i32 1, ptr %started_at
  %ncpu = call i32 @GetActiveProcessorCount(i16 65535)
  %small = icmp slt i32 %ncpu, 2
  %two = select i1 %small, i32 2, i32 %ncpu
  %big = icmp sgt i32 %two, 4
  %n = select i1 %big, i32 4, i32 %two
  %i = alloca i32, align 4
  store i32 0, ptr %i
  br label %spawn_loop
spawn_loop:
  %k = load i32, ptr %i
  %more = icmp slt i32 %k, %n
  br i1 %more, label %spawn, label %enqueue
spawn:
  %h = call ptr @CreateThread(ptr null, i64 0, ptr @carrot_rt_pool_main, ptr %io, i32 0, ptr null)
  %closed = call i32 @CloseHandle(ptr %h)
  %kn = add i32 %k, 1
  store i32 %kn, ptr %i
  br label %spawn_loop
enqueue:
  %tail_at = getelementptr %Reactor, ptr %io, i32 0, i32 10
  %tail = load ptr, ptr %tail_at
  %empty = icmp eq ptr %tail, null
  br i1 %empty, label %first, label %link
first:
  %head_at = getelementptr %Reactor, ptr %io, i32 0, i32 9
  store ptr %job, ptr %head_at
  br label %linked
link:
  store ptr %job, ptr %tail
  br label %linked
linked:
  store ptr %job, ptr %tail_at
  %cv_at = getelementptr %Reactor, ptr %io, i32 0, i32 8
  %cv = load ptr, ptr %cv_at
  call void @WakeConditionVariable(ptr %cv)
  call void @ReleaseSRWLockExclusive(ptr %lock)
  ret void
}

define i32 @carrot_rt_pool_main(ptr %io) {
entry:
  br label %loop
loop:
  %lock_at = getelementptr %Reactor, ptr %io, i32 0, i32 7
  %lock = load ptr, ptr %lock_at
  call void @AcquireSRWLockExclusive(ptr %lock)
  br label %check
check:
  %head_at = getelementptr %Reactor, ptr %io, i32 0, i32 9
  %job = load ptr, ptr %head_at
  %none = icmp eq ptr %job, null
  br i1 %none, label %idle, label %take
idle:
  %cv_at = getelementptr %Reactor, ptr %io, i32 0, i32 8
  %cv = load ptr, ptr %cv_at
  %wr = call i32 @SleepConditionVariableSRW(ptr %cv, ptr %lock, i32 -1, i32 0)
  br label %check
take:
  %next_at = getelementptr i8, ptr %job, i64 0
  %next = load ptr, ptr %next_at
  store ptr %next, ptr %head_at
  %now_empty = icmp eq ptr %next, null
  br i1 %now_empty, label %clear_tail, label %unlocked
clear_tail:
  %tail_at = getelementptr %Reactor, ptr %io, i32 0, i32 10
  store ptr null, ptr %tail_at
  br label %unlocked
unlocked:
  call void @ReleaseSRWLockExclusive(ptr %lock)
  %code_at = getelementptr i8, ptr %job, i64 8
  %code = load ptr, ptr %code_at
  %env_at = getelementptr i8, ptr %job, i64 16
  %env = load ptr, ptr %env_at
  call void %code(ptr %env, i1 true)
  %wait_at = getelementptr i8, ptr %job, i64 24
  %wait = load ptr, ptr %wait_at
  %iocp_at = getelementptr %Reactor, ptr %io, i32 0, i32 0
  %iocp = load i64, ptr %iocp_at
  %posted = call i32 @PostQueuedCompletionStatus(i64 %iocp, i32 0, i64 2, ptr %wait)
  call void @free(ptr %job)
  br label %loop
}
