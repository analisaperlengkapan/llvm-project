define void @f() {
entry:
  %a = alloca target("spirv.Literal"), align 8
  %b = alloca target("spirv.IntegralConstant"), align 8
  %c = alloca target("spirv.Padding", 7), align 8
  ret void
}
