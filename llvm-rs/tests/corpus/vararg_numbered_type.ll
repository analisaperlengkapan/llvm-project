%0 = type { i32 }

declare void @g(...)

define void @f() {
  call void (...) @g(%0 poison)
  ret void
}
