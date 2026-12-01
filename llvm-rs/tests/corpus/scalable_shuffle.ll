define <vscale x 4 x i32> @same(<vscale x 4 x i32> %a, <vscale x 4 x i32> %b) {
entry:
  %r = shufflevector <vscale x 4 x i32> %a, <vscale x 4 x i32> %b, <vscale x 4 x i32> zeroinitializer
  ret <vscale x 4 x i32> %r
}

define <vscale x 8 x i32> @widen(<vscale x 4 x i32> %a, <vscale x 4 x i32> %b) {
entry:
  %r = shufflevector <vscale x 4 x i32> %a, <vscale x 4 x i32> %b, <vscale x 8 x i32> zeroinitializer
  ret <vscale x 8 x i32> %r
}

define <vscale x 4 x i32> @poison_mask(<vscale x 4 x i32> %a, <vscale x 4 x i32> %b) {
entry:
  %r = shufflevector <vscale x 4 x i32> %a, <vscale x 4 x i32> %b, <vscale x 4 x i32> poison
  ret <vscale x 4 x i32> %r
}

define <vscale x 4 x i32> @undef_mask(<vscale x 4 x i32> %a, <vscale x 4 x i32> %b) {
entry:
  %r = shufflevector <vscale x 4 x i32> %a, <vscale x 4 x i32> %b, <vscale x 4 x i32> undef
  ret <vscale x 4 x i32> %r
}
