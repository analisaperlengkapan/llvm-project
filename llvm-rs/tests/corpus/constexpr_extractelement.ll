source_filename = "constexpr_extractelement.c"

@a = global i32 extractelement (<4 x i32> <i32 10, i32 20, i32 30, i32 40>, i32 2)
@b = global i32 extractelement (<4 x i32> zeroinitializer, i32 2)
@c = global i32 extractelement (<4 x i32> undef, i32 2)
@d = global i32 extractelement (<4 x i32> poison, i32 2)
@e = global i32 extractelement (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, i32 7)
@f = global i32 extractelement (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, i32 undef)
@g = global float extractelement (<4 x float> zeroinitializer, i32 2)
@h = global ptr extractelement (<4 x ptr> zeroinitializer, i32 2)
@i = global half extractelement (<4 x half> zeroinitializer, i32 2)
@j = global fp128 extractelement (<4 x fp128> zeroinitializer, i32 2)
