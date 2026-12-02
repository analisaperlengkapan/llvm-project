@a = global i32 extractelement (<vscale x 2 x i32> zeroinitializer, i32 1)
@b = global i32 extractelement (<vscale x 2 x i32> poison, i32 2)
@c = global i32 extractelement (<vscale x 2 x i32> undef, i32 2)
@d = global i32 extractelement (<vscale x 2 x i32> zeroinitializer, i32 2)
