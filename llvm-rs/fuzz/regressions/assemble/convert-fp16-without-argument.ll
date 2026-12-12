define i16 @f(float %x) {
  %r = call i16 @llvm.convert.to.fp16.f32()
  %s = call float @llvm.convert.from.fp16.f32()
  %t = call i16 @llvm.convert.to.fp16(float %x)
  ret i16 %r
}
declare i16 @llvm.convert.to.fp16.f32()
declare float @llvm.convert.from.fp16.f32(i16)
declare i16 @llvm.convert.to.fp16(float)
