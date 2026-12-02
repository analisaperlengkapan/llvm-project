source_filename = "allocation_parameter_attrs.c"

declare ptr @alloc(i64 allocalign, ptr allocptr)

define ptr @f(i64 %n, ptr %p) {
entry:
  %r = call ptr @alloc(i64 %n, ptr %p)
  ret ptr %r
}
