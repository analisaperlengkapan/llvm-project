; An array of integers is one constant however it is written, and one that is
; all zero is `zeroinitializer`. Metadata nodes of equal constants are equal.

@a = constant [0 x i8] c""
@b = constant [1 x i8] c"\00"
@c = constant { [2 x i8], i32 } { [2 x i8] c"\00\00", i32 0 }
@d = constant [2 x [1 x i8]] [[1 x i8] c"\00", [1 x i8] c"a"]
@e = constant [2 x [1 x i8]] [[1 x i8] c"\00", [1 x i8] zeroinitializer]
@f = constant [3 x i8] [i8 97, i8 0, i8 -1]
@g = constant [2 x i8] [i8 97, i8 undef]
@h = constant [2 x i8] [i8 0, i8 0]
@i = constant [0 x i8] []

!named = !{!0, !1, !2, !3, !4, !5, !6}
!0 = !{[2 x i8] c"ab"}
!1 = !{[2 x i8] [i8 97, i8 98]}
!2 = !{fp128 0xL00000000000000000000000000000000}
!3 = !{fp128 0.0}
!4 = !{x86_fp80 1.0}
!5 = !{x86_fp80 0xK3FFF8000000000000000}
!6 = !{{ [2 x i8], i8 } { [2 x i8] [i8 97, i8 98], i8 1 }}
