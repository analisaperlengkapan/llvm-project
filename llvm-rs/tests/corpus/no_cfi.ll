@a = global ptr no_cfi @f

define void @g() {
entry:
  call void no_cfi @f()
  ret void
}

declare void @f()
