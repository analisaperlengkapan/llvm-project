target datalayout = "e-p0:32:32-p0:32:64-p:32:32-f32:32-f32:64-f032:32-a:64:64-a0:32:32"

%s = type { i32 }

define ptr @p_load(ptr %p) {
entry:
  %v = load ptr, ptr %p
  ret ptr %v
}

define float @f_load(ptr %p) {
entry:
  %v = load float, ptr %p
  ret float %v
}

define void @s_alloca() {
entry:
  %v = alloca %s
  ret void
}
