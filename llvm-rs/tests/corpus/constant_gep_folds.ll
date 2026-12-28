; getelementptr expressions without an offset are their base, or a vector of
; it, whatever the zero is written as.

%s = type { i32, <4 x i16> }

@a = external global %s
@b = global ptr getelementptr (i8, ptr @a)
@c = global ptr getelementptr inbounds (%s, ptr @a, i64 0, i32 0)
@d = global ptr getelementptr ([4 x i32], ptr @a, i64 0, i64 undef)
@e = global <2 x ptr> getelementptr (i8, ptr @a, <2 x i64> zeroinitializer)
@f = global <2 x ptr> getelementptr (i8, ptr @a, <2 x i64> undef)
@g = global <2 x ptr> getelementptr (%s, ptr @a, <2 x i64> zeroinitializer, i32 0)
@h = global <2 x ptr> getelementptr (i8, <2 x ptr> <ptr @a, ptr @b>, i64 0)
@i = global ptr getelementptr inrange(0, 8) (i8, ptr @a, i64 0)
@j = global ptr getelementptr (%s, ptr @a, i64 0, i32 1, i32 1)
@k = global <2 x ptr> getelementptr (i8, ptr @a, <2 x i64> <i64 1, i64 2>)
@l = global <2 x ptr> getelementptr (i8, ptr null, <2 x i64> zeroinitializer)
@m = global ptr getelementptr inrange(-4, 8) (i8, ptr null, i64 0)
@n = global ptr getelementptr inrange(0, 8) (i8, ptr @a)
@o = global ptr getelementptr inrange(-1, 18446744073709551616) (i8, ptr @a, i64 1)
@p = global ptr getelementptr inrange(-9223372036854775808, 9223372036854775807) (i8, ptr @a, i64 1)
