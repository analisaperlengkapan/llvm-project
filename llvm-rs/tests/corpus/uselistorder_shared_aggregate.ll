declare void @f()

@a = global { ptr, { ptr } } { ptr @f, { ptr } { ptr @f } }
@b = global { { ptr } } { { ptr } { ptr @f } }

uselistorder ptr @f, { 1, 0 }
