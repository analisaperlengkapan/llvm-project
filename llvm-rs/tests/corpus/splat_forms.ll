@array = global [1 x i32] [i32 7]
@struct = global { i32 } { i32 7 }
@vector = global <1 x i32> splat (i32 7)
@zero = global <4 x i32> zeroinitializer

define <4 x i32> @splat_value() {
  ret <4 x i32> splat (i32 3)
}
