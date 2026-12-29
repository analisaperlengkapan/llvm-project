; Words and numbers with no space between them, and hexadecimal integers, as
; LLLexer reads them.
%pair = type [2x{ i32, i8 }]
@a = global i32-1
@b = global [2x i8]c"ab"
@c = global <2x i32> <i32-1, i32u0x2>
@d = global %pair undef
@e = global i32 u0x10,align u0x8
@f = global i32 s0x10
@g = global i8 u0x1F0
@h = global i64 s0x80000000
@i = global i8 -340282366920938463463374607431768211457
@j = global i32 u0x100000000000000000000000000000000005
@k = addrspace(u0x1) global [u0x2 x i32] zeroinitializer
@l = global x86_fp80 0xK3FFF8
@m = global fp128 0xM00000000000000003FFF000000000000
@n = global ppc_fp128 0xL3FF00000000000000000000000000000
@o = global half 0xR3C00
@p = global float 0x7FF4000000000000
@q = global double +0x1.8p1

declare cc10 void @g1(i4 range(i4 u0x0, 5))
declare ccu0x10 void @g2(ptr align(u0x8))

define void @f1(i32 %x) {
  %s = add nsw i32%x,-2
  %p = getelementptr i32, ptr null, i32-1
  switch i32 %s, label %"1a" [ i32 u0x1, label %"0x1" i32-1, label %"i32-1" ]

1a:
  br label %"1.0"

0x1:
  br label %"1.0"

i32-1:
  br label %"1.0"

1.0:
  br label %"..."

...:
  ret void
}

!n = !{!0, ! u0x1}
!0 = !{i32 u0x5}
! 1 = !DIEnumerator(name: "a", value: s0x10)
