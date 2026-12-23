; ModuleID = 'cache.c'
source_filename = "cache.c"

@carrot_cache_scrub = internal unnamed_addr global i32 0, align 4
@carrot_cache_status = internal global i32 0, align 4
@.str = private unnamed_addr constant [18 x i8] c"CARROT_RT_NOCACHE\00", align 1
@.str.1 = private unnamed_addr constant [16 x i8] c"CARROT_RT_GUARD\00", align 1
@.str.2 = private unnamed_addr constant [16 x i8] c"CARROT_RT_SCRUB\00", align 1

; Function Attrs: nounwind
define hidden ptr @carrot_rt_small_alloc(i64 noundef %0) local_unnamed_addr #0 {
  %2 = add i64 %0, -1
  %3 = icmp ult i64 %2, 256
  %4 = and i64 %0, 7
  %5 = icmp eq i64 %4, 0
  %6 = and i1 %3, %5
  br i1 %6, label %7, label %11

7:                                                ; preds = %1
  %8 = lshr exact i64 %0, 3
  %9 = trunc nuw nsw i64 %8 to i32
  %10 = add nsw i32 %9, -1
  br label %21

11:                                               ; preds = %1
  %12 = tail call range(i64 0, 65) i64 @llvm.ctpop.i64(i64 %0)
  %13 = icmp eq i64 %12, 1
  br i1 %13, label %14, label %21

14:                                               ; preds = %11
  %15 = tail call range(i64 0, 65) i64 @llvm.cttz.i64(i64 %0, i1 true)
  %16 = add nsw i64 %15, -9
  %17 = icmp ult i64 %16, 4
  br i1 %17, label %18, label %21

18:                                               ; preds = %14
  %19 = trunc nuw nsw i64 %16 to i32
  %20 = or disjoint i32 %19, 32
  br label %21

21:                                               ; preds = %7, %11, %14, %18
  %22 = phi i32 [ %10, %7 ], [ %20, %18 ], [ 36, %14 ], [ 36, %11 ]
  %23 = tail call ptr @carrot_cache_current() #5
  %24 = icmp ult i32 %22, 36
  %25 = icmp ne ptr %23, null
  %26 = select i1 %24, i1 %25, i1 false
  br i1 %26, label %27, label %39

27:                                               ; preds = %21
  %28 = zext nneg i32 %22 to i64
  %29 = getelementptr inbounds nuw i8, ptr %23, i64 %28
  %30 = load i8, ptr %29, align 1, !tbaa !7
  %31 = icmp eq i8 %30, 0
  br i1 %31, label %39, label %32

32:                                               ; preds = %27
  %33 = getelementptr inbounds nuw i8, ptr %23, i64 40
  %34 = getelementptr inbounds nuw [32 x i8], ptr %33, i64 %28
  %35 = add i8 %30, -1
  store i8 %35, ptr %29, align 1, !tbaa !7
  %36 = zext i8 %35 to i64
  %37 = getelementptr inbounds nuw [8 x i8], ptr %34, i64 %36
  %38 = load ptr, ptr %37, align 8, !tbaa !8
  br label %41

39:                                               ; preds = %27, %21
  %40 = tail call ptr @malloc(i64 noundef %0) #5
  br label %41

41:                                               ; preds = %39, %32
  %42 = phi ptr [ %38, %32 ], [ %40, %39 ]
  ret ptr %42
}


declare ptr @malloc(i64 noundef) local_unnamed_addr #1

; Function Attrs: nounwind
define hidden void @carrot_rt_small_release(ptr noundef %0, i64 noundef %1) local_unnamed_addr #0 {
  %3 = add i64 %1, -1
  %4 = icmp ult i64 %3, 256
  %5 = and i64 %1, 7
  %6 = icmp eq i64 %5, 0
  %7 = and i1 %4, %6
  br i1 %7, label %8, label %12

8:                                                ; preds = %2
  %9 = lshr exact i64 %1, 3
  %10 = trunc nuw nsw i64 %9 to i32
  %11 = add nsw i32 %10, -1
  br label %22

12:                                               ; preds = %2
  %13 = tail call range(i64 0, 65) i64 @llvm.ctpop.i64(i64 %1)
  %14 = icmp eq i64 %13, 1
  br i1 %14, label %15, label %119

15:                                               ; preds = %12
  %16 = tail call range(i64 0, 65) i64 @llvm.cttz.i64(i64 %1, i1 true)
  %17 = add nsw i64 %16, -9
  %18 = icmp ult i64 %17, 4
  br i1 %18, label %19, label %119

19:                                               ; preds = %15
  %20 = trunc nuw nsw i64 %17 to i32
  %21 = or disjoint i32 %20, 32
  br label %22

22:                                               ; preds = %8, %19
  %23 = phi i32 [ %11, %8 ], [ %21, %19 ]
  %24 = icmp ne ptr %0, null
  %25 = icmp ult i32 %23, 36
  %26 = select i1 %24, i1 %25, i1 false
  br i1 %26, label %27, label %119

27:                                               ; preds = %22
  %28 = tail call ptr @carrot_cache_current() #5
  %29 = icmp eq ptr %28, null
  br i1 %29, label %30, label %101

30:                                               ; preds = %27
  %31 = load atomic i32, ptr @carrot_cache_status acquire, align 4
  %32 = icmp eq i32 %31, 0
  br i1 %32, label %33, label %91

33:                                               ; preds = %30
  %34 = cmpxchg ptr @carrot_cache_status, i32 0, i32 1 acq_rel acquire, align 4
  %35 = extractvalue { i32, i1 } %34, 1
  br i1 %35, label %36, label %119

36:                                               ; preds = %33
  %37 = tail call ptr @getenv(ptr noundef nonnull @.str) #5
  %38 = icmp eq ptr %37, null
  br i1 %38, label %45, label %39

39:                                               ; preds = %36
  %40 = load i8, ptr %37, align 1, !tbaa !7
  switch i8 %40, label %76 [
    i8 0, label %45
    i8 48, label %41
  ]

41:                                               ; preds = %39
  %42 = getelementptr inbounds nuw i8, ptr %37, i64 1
  %43 = load i8, ptr %42, align 1, !tbaa !7
  %44 = icmp eq i8 %43, 0
  br i1 %44, label %45, label %76

45:                                               ; preds = %41, %39, %36
  %46 = tail call ptr @getenv(ptr noundef nonnull @.str.1) #5
  %47 = icmp eq ptr %46, null
  br i1 %47, label %55, label %48

48:                                               ; preds = %45
  %49 = load i8, ptr %46, align 1, !tbaa !7
  switch i8 %49, label %54 [
    i8 0, label %55
    i8 48, label %50
  ]

50:                                               ; preds = %48
  %51 = getelementptr inbounds nuw i8, ptr %46, i64 1
  %52 = load i8, ptr %51, align 1, !tbaa !7
  %53 = icmp eq i8 %52, 0
  br label %55

54:                                               ; preds = %48
  br label %55

55:                                               ; preds = %54, %50, %48, %45
  %56 = phi i1 [ true, %48 ], [ true, %45 ], [ %53, %50 ], [ false, %54 ]
  %57 = tail call ptr @getenv(ptr noundef nonnull @.str.2) #5
  %58 = icmp eq ptr %57, null
  br i1 %58, label %67, label %59

59:                                               ; preds = %55
  %60 = load i8, ptr %57, align 1, !tbaa !7
  switch i8 %60, label %66 [
    i8 0, label %67
    i8 48, label %61
  ]

61:                                               ; preds = %59
  %62 = getelementptr inbounds nuw i8, ptr %57, i64 1
  %63 = load i8, ptr %62, align 1, !tbaa !7
  %64 = icmp ne i8 %63, 0
  %65 = zext i1 %64 to i32
  br label %67

66:                                               ; preds = %59
  br label %67

67:                                               ; preds = %66, %61, %59, %55
  %68 = phi i32 [ 0, %59 ], [ 0, %55 ], [ %65, %61 ], [ 1, %66 ]
  store i32 %68, ptr @carrot_cache_scrub, align 4, !tbaa !10
  br i1 %56, label %69, label %89

69:                                               ; preds = %67
  %70 = tail call i32 @carrot_cache_make_key(ptr noundef nonnull @carrot_cache_dispose) #5
  %71 = icmp eq i32 %70, 0
  br i1 %71, label %89, label %72

72:                                               ; preds = %69
  %73 = tail call i32 @atexit(ptr noundef nonnull @carrot_cache_finish_main) #5
  %74 = icmp eq i32 %73, 0
  %75 = select i1 %74, i32 2, i32 3
  br label %89

76:                                               ; preds = %41, %39
  %77 = tail call ptr @getenv(ptr noundef nonnull @.str.2) #5
  %78 = icmp eq ptr %77, null
  br i1 %78, label %87, label %79

79:                                               ; preds = %76
  %80 = load i8, ptr %77, align 1, !tbaa !7
  switch i8 %80, label %86 [
    i8 0, label %87
    i8 48, label %81
  ]

81:                                               ; preds = %79
  %82 = getelementptr inbounds nuw i8, ptr %77, i64 1
  %83 = load i8, ptr %82, align 1, !tbaa !7
  %84 = icmp ne i8 %83, 0
  %85 = zext i1 %84 to i32
  br label %87

86:                                               ; preds = %79
  br label %87

87:                                               ; preds = %86, %81, %79, %76
  %88 = phi i32 [ 0, %79 ], [ 0, %76 ], [ %85, %81 ], [ 1, %86 ]
  store i32 %88, ptr @carrot_cache_scrub, align 4, !tbaa !10
  br label %89

89:                                               ; preds = %87, %72, %69, %67
  %90 = phi i32 [ 3, %69 ], [ 3, %67 ], [ %75, %72 ], [ 3, %87 ]
  store atomic i32 %90, ptr @carrot_cache_status release, align 4
  br label %91

91:                                               ; preds = %89, %30
  %92 = phi i32 [ %31, %30 ], [ %90, %89 ]
  %93 = icmp eq i32 %92, 2
  br i1 %93, label %94, label %119

94:                                               ; preds = %91
  %95 = tail call ptr @calloc(i64 noundef 1, i64 noundef 1192) #5
  %96 = icmp eq ptr %95, null
  br i1 %96, label %119, label %97

97:                                               ; preds = %94
  %98 = tail call i32 @carrot_cache_associate(ptr noundef nonnull %95) #5
  %99 = icmp eq i32 %98, 0
  br i1 %99, label %100, label %101

100:                                              ; preds = %97
  tail call void @free(ptr noundef nonnull %95) #5
  br label %119

101:                                              ; preds = %27, %97
  %102 = phi ptr [ %28, %27 ], [ %95, %97 ]
  %103 = zext nneg i32 %23 to i64
  %104 = getelementptr inbounds nuw i8, ptr %102, i64 %103
  %105 = load i8, ptr %104, align 1, !tbaa !7
  %106 = icmp ult i8 %105, 4
  br i1 %106, label %107, label %119

107:                                              ; preds = %101
  %108 = load i32, ptr @carrot_cache_scrub, align 4, !tbaa !10
  %109 = icmp eq i32 %108, 0
  br i1 %109, label %112, label %110

110:                                              ; preds = %107
  tail call void @llvm.memset.p0.i64(ptr nonnull align 1 %0, i8 0, i64 %1, i1 false)
  %111 = load i8, ptr %104, align 1, !tbaa !7
  br label %112

112:                                              ; preds = %110, %107
  %113 = phi i8 [ %111, %110 ], [ %105, %107 ]
  %114 = getelementptr inbounds nuw i8, ptr %102, i64 40
  %115 = getelementptr inbounds nuw [32 x i8], ptr %114, i64 %103
  %116 = add i8 %113, 1
  store i8 %116, ptr %104, align 1, !tbaa !7
  %117 = zext i8 %113 to i64
  %118 = getelementptr inbounds nuw [8 x i8], ptr %115, i64 %117
  store ptr %0, ptr %118, align 8, !tbaa !8
  br label %120

119:                                              ; preds = %100, %94, %33, %91, %12, %15, %101, %22
  tail call void @free(ptr noundef %0) #5
  br label %120

120:                                              ; preds = %112, %119
  ret void
}

; Function Attrs: mustprogress nocallback nofree nosync nounwind willreturn memory(argmem: write)
declare void @llvm.memset.p0.i64(ptr writeonly captures(none), i8, i64, i1 immarg) #2

declare void @free(ptr noundef) local_unnamed_addr #1


; Function Attrs: nounwind
define internal void @carrot_cache_dispose(ptr noundef %0) #0 {
  %2 = icmp eq ptr %0, null
  br i1 %2, label %24, label %3

3:                                                ; preds = %1
  tail call void @carrot_cache_detached() #5
  %4 = getelementptr inbounds nuw i8, ptr %0, i64 40
  br label %5

5:                                                ; preds = %3, %21
  %6 = phi i64 [ 0, %3 ], [ %22, %21 ]
  %7 = getelementptr inbounds nuw i8, ptr %0, i64 %6
  %8 = load i8, ptr %7, align 1, !tbaa !7
  %9 = icmp eq i8 %8, 0
  br i1 %9, label %21, label %10

10:                                               ; preds = %5
  %11 = getelementptr inbounds nuw [32 x i8], ptr %4, i64 %6
  br label %13

12:                                               ; preds = %21
  tail call void @free(ptr noundef nonnull %0) #5
  br label %24

13:                                               ; preds = %10, %13
  %14 = phi i8 [ %8, %10 ], [ %19, %13 ]
  %15 = add i8 %14, -1
  store i8 %15, ptr %7, align 1, !tbaa !7
  %16 = zext i8 %15 to i64
  %17 = getelementptr inbounds nuw [8 x i8], ptr %11, i64 %16
  %18 = load ptr, ptr %17, align 8, !tbaa !8
  tail call void @free(ptr noundef %18) #5
  %19 = load i8, ptr %7, align 1, !tbaa !7
  %20 = icmp eq i8 %19, 0
  br i1 %20, label %21, label %13, !llvm.loop !11

21:                                               ; preds = %13, %5
  %22 = add nuw nsw i64 %6, 1
  %23 = icmp eq i64 %22, 36
  br i1 %23, label %12, label %5, !llvm.loop !13

24:                                               ; preds = %1, %12
  ret void
}

declare i32 @atexit(ptr noundef) local_unnamed_addr #1

; Function Attrs: nounwind
define internal void @carrot_cache_finish_main() #0 {
  store atomic i32 3, ptr @carrot_cache_status release, align 4
  %1 = tail call ptr @carrot_cache_current() #5
  %2 = icmp eq ptr %1, null
  br i1 %2, label %27, label %3

3:                                                ; preds = %0
  %4 = tail call i32 @carrot_cache_associate(ptr noundef null) #5
  %5 = icmp eq i32 %4, 0
  br i1 %5, label %27, label %6

6:                                                ; preds = %3
  tail call void @carrot_cache_detached() #5
  %7 = getelementptr inbounds nuw i8, ptr %1, i64 40
  br label %8

8:                                                ; preds = %23, %6
  %9 = phi i64 [ 0, %6 ], [ %24, %23 ]
  %10 = getelementptr inbounds nuw i8, ptr %1, i64 %9
  %11 = load i8, ptr %10, align 1, !tbaa !7
  %12 = icmp eq i8 %11, 0
  br i1 %12, label %23, label %13

13:                                               ; preds = %8
  %14 = getelementptr inbounds nuw [32 x i8], ptr %7, i64 %9
  br label %15

15:                                               ; preds = %15, %13
  %16 = phi i8 [ %11, %13 ], [ %21, %15 ]
  %17 = add i8 %16, -1
  store i8 %17, ptr %10, align 1, !tbaa !7
  %18 = zext i8 %17 to i64
  %19 = getelementptr inbounds nuw [8 x i8], ptr %14, i64 %18
  %20 = load ptr, ptr %19, align 8, !tbaa !8
  tail call void @free(ptr noundef %20) #5
  %21 = load i8, ptr %10, align 1, !tbaa !7
  %22 = icmp eq i8 %21, 0
  br i1 %22, label %23, label %15, !llvm.loop !11

23:                                               ; preds = %15, %8
  %24 = add nuw nsw i64 %9, 1
  %25 = icmp eq i64 %24, 36
  br i1 %25, label %26, label %8, !llvm.loop !13

26:                                               ; preds = %23
  tail call void @free(ptr noundef nonnull %1) #5
  br label %27

27:                                               ; preds = %26, %3, %0
  ret void
}

declare ptr @calloc(i64 noundef, i64 noundef) local_unnamed_addr #1


declare ptr @getenv(ptr noundef) local_unnamed_addr #1


; Function Attrs: nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none)
declare i64 @llvm.ctpop.i64(i64) #3

; Function Attrs: nocallback nofree nosync nounwind speculatable willreturn memory(none)
declare i64 @llvm.cttz.i64(i64, i1 immarg) #4

attributes #0 = { nounwind "min-legal-vector-width"="0" "no-builtins" "no-trapping-math"="true" "stack-protector-buffer-size"="8" }
attributes #1 = { "no-builtins" "no-trapping-math"="true" "stack-protector-buffer-size"="8" }
attributes #2 = { mustprogress nocallback nofree nosync nounwind willreturn memory(argmem: write) }
attributes #3 = { nocallback nocreateundeforpoison nofree nosync nounwind speculatable willreturn memory(none) }
attributes #4 = { nocallback nofree nosync nounwind speculatable willreturn memory(none) }
attributes #5 = { nobuiltin nounwind "no-builtins" }

!llvm.errno.tbaa = !{!2}

!0 = !{i32 8, !"PIC Level", i32 2}
!1 = !{i32 7, !"PIE Level", i32 2}
!2 = !{!3, !4, i64 0}
!3 = !{!"__libc_errno", !4, i64 0}
!4 = !{!"int", !5, i64 0}
!5 = !{!"omnipotent char", !6, i64 0}
!6 = !{!"Simple C/C++ TBAA"}
!7 = !{!5, !5, i64 0}
!8 = !{!9, !9, i64 0}
!9 = !{!"any pointer", !5, i64 0}
!10 = !{!4, !4, i64 0}
!11 = distinct !{!11, !12}
!12 = !{!"llvm.loop.mustprogress"}
!13 = distinct !{!13, !12}
