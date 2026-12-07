@var = global i32 0
@deact = global ptr null
@auth4 = global ptr ptrauth (ptr @var, i32 0, i64 0, ptr @deact)
@auth5 = global ptr ptrauth (ptr @var, i32 0, i64 0, ptr null, ptr @deact)
