%0 = type { i32 }

define void @f() {
  %x = freeze %0 poison
  ret void
}
