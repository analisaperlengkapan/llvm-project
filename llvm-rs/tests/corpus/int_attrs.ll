declare ptr @alloc(i64, i64, i64) allocsize(1, 2) vscale_range(2, 32)

define ptr @caller(i64 %n) {
entry:
  %p = call ptr @alloc(i64 %n, i64 8, i64 16) allocsize(1, 2) vscale_range(2, 32)
  ret ptr %p
}
