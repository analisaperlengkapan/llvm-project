declare i32 @g()

define i32 @f(i1 %c) {
entry:
  br label %loop
loop:
  %0 = phi i32 [ 0, %entry ], [ %1, %loop ]
  call i32 @g()
  br label %loop
}
