declare void @f()
declare void @h()

@a = global { ptr } { ptr @f }
@b = global { ptr, i32 } { ptr @f, i32 7 }

@c = global { ptr, ptr, i32 } { ptr @h, ptr @h, i32 1 }
@d = global { ptr, ptr, i32 } { ptr @h, ptr @h, i32 2 }

uselistorder ptr @f, { 1, 0 }
uselistorder ptr @h, { 3, 2, 1, 0 }
