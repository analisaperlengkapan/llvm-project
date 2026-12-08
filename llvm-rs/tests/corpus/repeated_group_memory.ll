declare i32 @load(ptr) #0
declare void @write(ptr) #1

attributes #0 = { readnone }
attributes #0 = { memory(read) }
attributes #1 = { readonly argmemonly }
attributes #1 = { memory(write) }
