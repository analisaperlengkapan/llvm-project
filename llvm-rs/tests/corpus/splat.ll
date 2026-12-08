@f0 = global <4 x i32> splat (i32 0)
@f5 = global <4 x i32> splat (i32 5)
@fp = global <4 x i32> splat (i32 poison)
@fu = global <4 x i32> splat (i32 undef)
@fn = global <4 x ptr> splat (ptr null)
@fd = global <4 x double> splat (double 0.0)

define <vscale x 4 x i32> @s0() {
  ret <vscale x 4 x i32> splat (i32 0)
}

define <vscale x 4 x i32> @s5() {
  ret <vscale x 4 x i32> splat (i32 5)
}

define <vscale x 4 x i32> @sp() {
  ret <vscale x 4 x i32> splat (i32 poison)
}

define <vscale x 4 x i32> @su() {
  ret <vscale x 4 x i32> splat (i32 undef)
}
