source_filename = "scalable_constexpr.c"

define <vscale x 4 x i32> @insert() {
  ret <vscale x 4 x i32> insertelement (<vscale x 4 x i32> poison, i32 5, i32 0)
}

define <vscale x 4 x i32> @shuffle() {
  ret <vscale x 4 x i32> shufflevector (<vscale x 4 x i32> poison, <vscale x 4 x i32> poison, <vscale x 4 x i32> zeroinitializer)
}

define <vscale x 8 x i32> @widen() {
  ret <vscale x 8 x i32> shufflevector (<vscale x 4 x i32> insertelement (<vscale x 4 x i32> poison, i32 5, i32 1), <vscale x 4 x i32> poison, <vscale x 8 x i32> zeroinitializer)
}

define <vscale x 2 x i32> @narrow() {
  ret <vscale x 2 x i32> shufflevector (<vscale x 4 x i32> insertelement (<vscale x 4 x i32> poison, i32 5, i32 1), <vscale x 4 x i32> poison, <vscale x 2 x i32> zeroinitializer)
}
