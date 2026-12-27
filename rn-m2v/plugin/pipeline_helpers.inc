// Pointer storage survives synchronous FFI calls even with ARC last-use elision.
static id rn_pipeline_error(NSError **error, NSString *why) {
    if (error) *error = [NSError errorWithDomain:@"rn-m2v" code:1 userInfo:@{NSLocalizedDescriptionKey:why}];
    return nil;
}
static BOOL rn_dims(MTLSize size, uint32_t out[3]) {
    if (size.width > UINT32_MAX || size.height > UINT32_MAX || size.depth > UINT32_MAX) return NO;
    out[0] = size.width; out[1] = size.height; out[2] = size.depth;
    return YES;
}
static MTLSize rn_size(const uint32_t dims[3]) { return MTLSizeMake(dims[0], dims[1], dims[2]); }

static BOOL rn_pack_fn(id value, rn_m2v_fn *f, NSMutableArray *keep) {
    if (!value) return YES;
    if (![value isKindOfClass:RedNaviM2VFunction.class]) return NO;
    RedNaviM2VFunction *fn = value;
    [keep addObject:fn];
    f->library = fn.library.handle;
    f->name = fn.functionName.UTF8String;
    f->alias = fn.specializedName.UTF8String;
    f->specialized = fn.specialized;
    f->binary = (fn.options & MTLFunctionOptionCompileToBinary) != 0;
    if (fn.constants.count) {
        NSMutableData *data = [NSMutableData dataWithLength:sizeof(rn_m2v_constant) * fn.constants.count];
        [keep addObject:data];
        f->values = data.bytes;
        f->count = pack_constants(fn.constants, data.mutableBytes, (uint32_t)fn.constants.count);
    }
    return f->library && f->name;
}

static BOOL rn_pack_lists(NSArray *normal, NSArray *priv, NSArray *binary, rn_m2v_links *out, NSMutableArray *keep) {
    NSUInteger count = normal.count + priv.count + binary.count;
    if (!count) return YES;
    if (count > UINT32_MAX) return NO;
    NSMutableData *data = [NSMutableData dataWithLength:count * sizeof(rn_m2v_fn)];
    [keep addObject:data];
    rn_m2v_fn *items = data.mutableBytes;
    out->items = items;
    NSArray *lists[] = {normal, priv, binary};
    for (unsigned k=0; k<3; k++) {
        for (id f in lists[k]) {
            if (!rn_pack_fn(f, &items[out->count], keep)) return NO;
            items[out->count++].kind = k;
        }
    }
    return YES;
}
static BOOL rn_pack_links(MTLLinkedFunctions *group, rn_m2v_links *out, NSMutableArray *keep) {
    return !group.groups.count && rn_pack_lists(group.functions, group.privateFunctions, group.binaryFunctions, out, keep);
}
static NSArray *rn_callable(MTLLinkedFunctions *group) {
    return [(group.functions ?: @[]) arrayByAddingObjectsFromArray:group.binaryFunctions ?: @[]];
}
