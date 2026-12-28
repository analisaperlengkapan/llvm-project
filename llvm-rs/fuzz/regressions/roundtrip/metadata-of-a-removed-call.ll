define void @f(ptr %p) {
  call void @llvm.lifetime.start.p0(i64 4, ptr %p), !foo !2
  call void @llvm.stackprotectorcheck(ptr %p), !foo !1
  ret void, !foo !0
}

declare void @llvm.lifetime.start.p0(i64, ptr)
declare void @llvm.stackprotectorcheck(ptr)

!0 = distinct !{}
!1 = distinct !{!0}
!2 = distinct !{!1}
