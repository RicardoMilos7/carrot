; Linux x86_64/aarch64 synchronous hardware instruction counter for a single opt-in probe.
; No signal handlers, sample collection, privileges, files or external perf process. Restrict
; to the current thread's user instructions; an unsupported or multiplexed event is unavailable.
@carrot.perf.fd = internal global i32 -1
declare i64 @syscall(i64, ...)
declare i32 @ioctl(i32, i64, ...)
declare i64 @read(i32, ptr, i64)
declare i32 @close(i32)
declare void @llvm.memset.p0.i64(ptr, i8, i64, i1 immarg)

define void @carrot.perf.hw.begin() {
entry:
  %attr = alloca [64 x i8], align 8
  call void @llvm.memset.p0.i64(ptr %attr, i8 0, i64 64, i1 false)
  ; linux/perf_event.h: PERF_TYPE_HARDWARE is zero. Use the original 64-byte ABI.
  %size = getelementptr i8, ptr %attr, i64 4
  store i32 64, ptr %size, align 4
  %event = getelementptr i8, ptr %attr, i64 8
  store i64 1, ptr %event, align 8 ; PERF_COUNT_HW_INSTRUCTIONS
  %format = getelementptr i8, ptr %attr, i64 32
  store i64 3, ptr %format, align 8 ; total_time_enabled | total_time_running
  %flags = getelementptr i8, ptr %attr, i64 40
  store i64 101, ptr %flags, align 8 ; disabled, pinned, exclude_kernel, exclude_hv
  %fd64 = call i64 (i64, ...) @syscall(i64 @NR@, ptr %attr, i64 0, i64 -1, i64 -1, i64 8)
  %fd = trunc i64 %fd64 to i32
  %valid = icmp sge i32 %fd, 0
  br i1 %valid, label %enable, label %unavailable
enable:
  %r = call i32 (i32,i64,...) @ioctl(i32 %fd, i64 9216, i64 0) ; PERF_EVENT_IOC_ENABLE
  %ok = icmp eq i32 %r, 0
  br i1 %ok, label %keep, label %discard
keep:
  store i32 %fd, ptr @carrot.perf.fd
  ret void
discard:
  call i32 @close(i32 %fd)
  br label %unavailable
unavailable:
  store i32 -1, ptr @carrot.perf.fd
  ret void
}

define {i64,i64} @carrot.perf.hw.end() {
entry:
  %fd = load i32, ptr @carrot.perf.fd
  %valid = icmp sge i32 %fd, 0
  br i1 %valid, label %disable, label %unavailable
disable:
  %r = call i32 (i32,i64,...) @ioctl(i32 %fd, i64 9217, i64 0) ; PERF_EVENT_IOC_DISABLE
  store i32 -1, ptr @carrot.perf.fd
  %data = alloca [3 x i64], align 8
  %n = call i64 @read(i32 %fd, ptr %data, i64 24)
  call i32 @close(i32 %fd)
  %stopped = icmp eq i32 %r, 0
  %full = icmp eq i64 %n, 24
  %ok = and i1 %stopped, %full
  br i1 %ok, label %inspect, label %unavailable
inspect:
  %time1 = getelementptr i64, ptr %data, i64 1
  %time2 = getelementptr i64, ptr %data, i64 2
  %enabled = load i64, ptr %time1
  %running = load i64, ptr %time2
  %scheduled = icmp ne i64 %running, 0
  %complete = icmp eq i64 %enabled, %running
  %counted = and i1 %scheduled, %complete
  br i1 %counted, label %report, label %unavailable
report:
  %count = load i64, ptr %data
  %pair = insertvalue {i64,i64} {i64 1,i64 0}, i64 %count, 1
  ret {i64,i64} %pair
unavailable:
  ret {i64,i64} zeroinitializer
}
