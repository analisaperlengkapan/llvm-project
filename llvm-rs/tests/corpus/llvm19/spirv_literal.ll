define void @f() {
entry:
  %a = alloca target("spirv.Literal")
  %b = alloca target("spirv.IntegralConstant")
  %c = alloca target("spirv.Padding", 7)
  ret void
}
