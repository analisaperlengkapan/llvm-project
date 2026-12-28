define void @f(i1 %x) {
entry:
  br i1 %x, label %"a, b", label %b

"a, b":
  br label %"end ; preds = %z, %y"

b:
  br label %"end ; preds = %z, %y"

"end ; preds = %z, %y":
  ret void

  uselistorder label %"end ; preds = %z, %y", { 1, 0 }
}
