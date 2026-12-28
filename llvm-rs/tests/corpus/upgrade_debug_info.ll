; What an upgrade makes of a call has the place in the source of the call, and
; the debug records before it stay there. A call that goes takes its metadata
; with it: nothing refers to !11 or !12 then.

define i32 @f(i32 %a, ptr %p, <4 x float> %v) !dbg !5 {
    #dbg_value(i32 %a, !9, !DIExpression(), !8)
  %abs = call i32 @llvm.x86.sse41.ptestc(<4 x float> %v, <4 x float> %v), !dbg !8
  %s = alloca i32, align 4
    #dbg_value(i32 %abs, !9, !DIExpression(), !8)
  call void @llvm.lifetime.start.p0(i64 4, ptr %s), !dbg !13
  call void @llvm.lifetime.start.p0(i64 4, ptr %p), !dbg !12
  call void @llvm.stackprotectorcheck(ptr %p), !dbg !12, !foo !11
  %r = add i32 %abs, 1
    #dbg_value(i32 %r, !9, !DIExpression(), !8)
  call void @llvm.stackprotectorcheck(ptr %p), !dbg !12
    #dbg_value(i32 7, !9, !DIExpression(), !8)
  ret i32 %r, !dbg !8
}

define float @half(i16 %h, double %d) !dbg !14 {
    #dbg_value(i16 %h, !15, !DIExpression(), !16)
  %a = call float @llvm.convert.from.fp16.f32(i16 %h), !dbg !16, !foo !0
    #dbg_value(i32 1, !15, !DIExpression(), !16)
  %b = call i16 @llvm.convert.to.fp16.f64(double %d), !dbg !17
  %c = call float @llvm.convert.from.fp16.f32(i16 %b)
  ret float %a, !dbg !16
}

declare float @llvm.convert.from.fp16.f32(i16)
declare i16 @llvm.convert.to.fp16.f64(double)

declare i32 @llvm.x86.sse41.ptestc(<4 x float>, <4 x float>)
declare void @llvm.stackprotectorcheck(ptr)
declare void @llvm.lifetime.start.p0(i64, ptr)

!llvm.dbg.cu = !{!1}
!llvm.module.flags = !{!3}

!0 = !{}
!1 = distinct !DICompileUnit(language: DW_LANG_C99, file: !2, emissionKind: FullDebug)
!2 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = !DISubroutineType(types: !0)
!5 = distinct !DISubprogram(name: "f", scope: !2, file: !2, line: 1, type: !4, unit: !1, spFlags: DISPFlagDefinition)
!8 = !DILocation(line: 1, scope: !5)
!9 = !DILocalVariable(name: "x", scope: !5, file: !2, line: 1, type: !10)
!10 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!11 = distinct !{!"gone"}
!12 = !DILocation(line: 12, scope: !5)
!13 = !DILocation(line: 13, scope: !5)
!14 = distinct !DISubprogram(name: "half", scope: !2, file: !2, line: 2, type: !4, unit: !1, spFlags: DISPFlagDefinition)
!15 = !DILocalVariable(name: "y", scope: !14, file: !2, line: 2, type: !10)
!16 = !DILocation(line: 2, scope: !14)
!17 = !DILocation(line: 3, scope: !14)
