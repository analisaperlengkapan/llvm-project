declare <4 x i32> @llvm.experimental.vp.strided.load.v4i32.i64()

define void @f() {
  call <4 x i32> @llvm.experimental.vp.strided.load.v4i32.i64()
  ret void
}
