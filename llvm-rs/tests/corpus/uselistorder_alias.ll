define void @f() {
  ret void
}

@g = global ptr @f
@a = alias i8, ptr getelementptr (i8, ptr @f, i64 1)

uselistorder ptr @f, { 1, 0 }
