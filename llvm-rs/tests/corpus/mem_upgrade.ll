; The old memory intrinsics with an alignment argument. The new call keeps the
; attributes and the place in the source, and loses `tail` and the rest.

define void @f(ptr %a, ptr %b, i64 %n) !dbg !5 {
  tail call void @llvm.memcpy.p0.p0.i64(ptr align 4 %a, ptr nonnull align 2 dereferenceable(4) %b, i64 %n, i32 8, i1 false) nounwind, !dbg !8, !tbaa.struct !0
  call void @llvm.memcpy.p0.p0.i64(ptr align 4 %a, ptr align 2 %b, i64 %n, i32 0, i1 false)
  call void @llvm.memmove.p0.p0.i64(ptr %a, ptr %b, i64 %n, i32 1, i1 true), !dbg !8
  notail call void @llvm.memset.p0.i64(ptr writeonly align 1 %a, i8 0, i64 %n, i32 16, i1 false), !dbg !8
  ret void, !dbg !8
}

declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i32, i1)
declare void @llvm.memmove.p0.p0.i64(ptr, ptr, i64, i32, i1)
declare void @llvm.memset.p0.i64(ptr, i8, i64, i32, i1)

!llvm.dbg.cu = !{!1}
!llvm.module.flags = !{!3}

!0 = !{}
!1 = distinct !DICompileUnit(language: DW_LANG_C99, file: !2, emissionKind: FullDebug)
!2 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = !DISubroutineType(types: !0)
!5 = distinct !DISubprogram(name: "f", scope: !2, file: !2, line: 1, type: !4, unit: !1, spFlags: DISPFlagDefinition)
!8 = !DILocation(line: 1, scope: !5)
