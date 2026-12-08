define void @f(ptr %p) {
entry:
  %v = load i64, ptr %p, !noalias !DIExpression()
  ret void
}
