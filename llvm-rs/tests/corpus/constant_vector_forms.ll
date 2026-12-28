; Constants that C++ gives one form when it creates them.

%empty = type {}
%s = type { [4 x i32], i32, i32, i64 }

@value = global %s zeroinitializer
@a = global ptr extractelement (<2 x ptr> zeroinitializer, i32 0)
@b = global i64 extractelement (<2 x i64> <i64 ptrtoint (ptr @value to i64), i64 7>, i32 1)
@c = global i64 extractelement (<2 x i64> insertelement (<2 x i64> zeroinitializer, i64 5, i64 ptrtoint (ptr @value to i64)), i32 1)
@d = global i64 extractelement (<2 x i64> undef, i32 1)
@e = global i64 extractelement (<2 x i64> zeroinitializer, i32 9)
@f = global i64 extractelement (<2 x i64> <i64 1, i64 2>, i32 undef)
@g = global i64 extractelement (<vscale x 2 x i64> zeroinitializer, i32 3)
@h = global i64 extractelement (<2 x i64> splat (i64 4), i64 ptrtoint (ptr @value to i64))
@i = global i64 extractelement (<2 x i64> poison, i64 ptrtoint (ptr @value to i64))
@j = global x86_fp80 extractelement (<2 x x86_fp80> zeroinitializer, i64 1)
@k = global <2 x i64> splat (i64 undef)
@l = global <2 x i64> <i64 undef, i64 poison>
@m = global ptr getelementptr (%empty, ptr @value, i64 ptrtoint (ptr @m to i64))
@n = global <2 x ptr> getelementptr (%s, <2 x ptr> <ptr @value, ptr @value>, <2 x i64> zeroinitializer, i32 0, <2 x i64> <i64 3, i64 3>)
@o = global <2 x ptr> getelementptr (%s, <2 x ptr> <ptr @value, ptr @value>, i64 0, i32 3)
@p = global <2 x ptr> getelementptr ([2 x i32], <2 x ptr> <ptr @value, ptr @a>, i64 1, i64 undef)
@q = global <2 x ptr> getelementptr ([2 x i32], ptr @value, <2 x i64> <i64 1, i64 2>, i64 poison)
@r = global <2 x ptr> <ptr extractelement (<2 x ptr> insertelement (<2 x ptr> zeroinitializer, ptr @value, i64 ptrtoint (ptr @value to i64)), i32 1), ptr extractelement (<2 x ptr> zeroinitializer, i32 1)>
