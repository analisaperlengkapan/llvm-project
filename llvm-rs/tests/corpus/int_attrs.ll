declare ptr @alloc(i64, i64, i64) allocsize(1, 2) vscale_range(2, 32)
declare ptr @malloc(i64) allocsize(0)
declare void @vscale_single() vscale_range(2)
declare void @vscale_unbounded() vscale_range(2, 0)
declare ptr @hex(i64, i64) allocsize(u0x0, u0x1) vscale_range(u0x2, u0x10)

attributes #0 = {
  allocsize(
    1,
    2)
  vscale_range(
    2,
    16
  )
}
declare ptr @wrapped(i64, i64, i64) #0

define ptr @caller(i64 %n) {
entry:
  %p = call ptr @alloc(i64 %n, i64 8, i64 16) allocsize(1, 2) vscale_range(2, 32)
  ret ptr %p
}
