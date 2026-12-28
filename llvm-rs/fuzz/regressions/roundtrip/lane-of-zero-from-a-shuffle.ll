@v = global i8 0
@s = global <2 x ptr> shufflevector (<2 x ptr> insertelement (<2 x ptr> zeroinitializer, ptr @v, i64 ptrtoint (ptr @v to i64)), <2 x ptr> zeroinitializer, <2 x i32> <i32 1, i32 2>)
