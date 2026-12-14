declare i16 @llvm.convert.to.fp16.f32(float)

define i16 @f() {
  %r = call i16 @llvm.convert.to.fp16.f32()
  ret i16 %r
}
