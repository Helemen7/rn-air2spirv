- (void)useResource:(id<MTLResource>)v usage:(MTLResourceUsage)u { rn_declare(_commands,v,u); }
- (void)useResources:(const id<MTLResource> [])v count:(NSUInteger)n usage:(MTLResourceUsage)u {
    for (NSUInteger j=0;j<n && !_commands.error;j++) rn_declare(_commands,v[j],u);
}
- (void)useHeap:(id<MTLHeap>)heap { rn_declare(_commands,heap,MTLResourceUsageRead); }
- (void)useHeaps:(const id<MTLHeap> [])heaps count:(NSUInteger)count {
    for (NSUInteger j=0;j<count && !_commands.error;j++) [self useHeap:heaps[j]];
}
