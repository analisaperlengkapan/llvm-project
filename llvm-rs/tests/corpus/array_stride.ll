target datalayout = "e-i32:64"
define ptr @f(ptr %p) {
  %q = getelementptr [2 x i32], ptr %p, i64 1
  ret ptr %q
}
