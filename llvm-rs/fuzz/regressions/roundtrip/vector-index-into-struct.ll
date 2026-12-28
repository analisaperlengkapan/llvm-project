%s = type { [4 x i32], i32, i32, i64 }

@c = external global %s
@n = global <2 x ptr> getelementptr (%s, <2 x ptr> <ptr @c, ptr @c>, <2 x i64> zeroinitializer, i32 0, <2 x i64> <i64 3, i64 3>)
@o = global <2 x ptr> getelementptr ([2 x i32], <2 x ptr> <ptr @c, ptr @n>, i64 1, i64 undef)
