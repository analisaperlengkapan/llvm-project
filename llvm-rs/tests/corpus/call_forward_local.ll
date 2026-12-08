declare void @g(i32)

define void @f() {
entry:
  br label %def
use:
  call void @g(i32 %x)
  ret void
def:
  %x = add i32 1, 2
  br label %use
}
