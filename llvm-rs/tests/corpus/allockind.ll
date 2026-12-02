source_filename = "allockind.c"

declare ptr @alloc(i64) allockind("alloc,zeroed,aligned") allocsize(0)

define ptr @f(i64 %n) {
entry:
  %p = call ptr @alloc(i64 %n) allockind("realloc,aligned") allocsize(0)
  ret ptr %p
}
