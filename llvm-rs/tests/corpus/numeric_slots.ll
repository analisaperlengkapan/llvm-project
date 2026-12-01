define i64 @numeric_params(i64 %0, i64 %1) {
entry:
  %2 = add i64 %0, %1
  %3 = mul i64 %2, %1
  ret i64 %3
}

define i64 @numeric_loop(i64 %0) {
entry:
  br label %loop
loop:
  %1 = phi i64 [ 0, %entry ], [ %2, %loop ]
  %2 = add i64 %1, 1
  %3 = icmp slt i64 %2, %0
  br i1 %3, label %loop, label %done
done:
  ret i64 %2
}
