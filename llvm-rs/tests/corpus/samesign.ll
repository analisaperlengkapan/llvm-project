define i1 @scalar(i32 %a, i32 %b) {
  %r = icmp samesign ult i32 %a, %b
  ret i1 %r
}

define <2 x i1> @vector(<2 x i32> %a, <2 x i32> %b) {
  %r = icmp samesign ule <2 x i32> %a, %b
  ret <2 x i1> %r
}
