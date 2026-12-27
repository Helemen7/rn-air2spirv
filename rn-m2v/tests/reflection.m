// Read the public fixture modules through the bundle and the Metal protocols.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#define CHECK(x) do {if (!(x)) {fprintf(stderr,"reflection:%d: %s\n",__LINE__,#x);return 1;}} while (0)
static id<MTLLibrary> library(id<MTLDevice> dev,NSString *dir,NSString *name) {
    NSData *data=[NSData dataWithContentsOfFile:[dir stringByAppendingPathComponent:name]];
    if (!data) return nil;
    dispatch_data_t bytes=dispatch_data_create(data.bytes,data.length,NULL,DISPATCH_DATA_DESTRUCTOR_DEFAULT);
    NSError *error=nil;
    id<MTLLibrary> lib=[dev newLibraryWithData:bytes error:&error];
    if (!lib) NSLog(@"%@",error);
    return lib;
}
int main(int argc,char **argv) {
    @autoreleasepool {
        CHECK(argc==3 && [[NSBundle bundleWithPath:@(argv[1])] loadAndReturnError:NULL]);
        CHECK(!NSClassFromString(@"RedNaviMTLDevice"));
        id<MTLDevice> device=[NSClassFromString(@"RedNaviM2VDevice") new];
        NSString *dir=@(argv[2]);
        id<MTLLibrary> lib=library(device,dir,@"tessellation.bc");
        id<MTLFunction> f=[lib newFunctionWithName:@"reflection_tessellation"];
        CHECK(f && f.patchType==MTLPatchTypeQuad && f.patchControlPointCount==4);
        CHECK(f.vertexAttributes.count==2 && f.stageInputAttributes.count==2);
        CHECK(f.vertexAttributes.firstObject.patchControlPointData && f.stageInputAttributes.lastObject.patchData);
        CHECK(f.stageInputAttributes.lastObject.attributeIndex==3);
        lib=library(device,dir,@"constant_branches.bc");
        f=[lib newFunctionWithName:@"cb_read_div"];
        MTLFunctionConstant *c=f.functionConstantsDictionary[@"cb_flag"];
        CHECK(c && c.index==0 && c.type==MTLDataTypeBool);
        lib=library(device,dir,@"argument_buffers.bc");
        f=[lib newFunctionWithName:@"reflection_argument_buffers"];
        CHECK(f && f.functionType==MTLFunctionTypeKernel && f.patchControlPointCount==-1);
        MTLFunctionReflection *r=[lib reflectionForFunctionWithName:f.name];
        CHECK(r && r.bindings.count==3 && ![lib reflectionForFunctionWithName:@"missing"]);
        id<MTLBufferBinding> b=(id)r.bindings.firstObject;
        CHECK([b conformsToProtocol:@protocol(MTLBufferBinding)] && b.index==0 && [b.name isEqual:@"args"]);
        CHECK(b.bufferPointerType.elementIsArgumentBuffer);
        MTLStructMember *textures=[b.bufferStructType memberByName:@"texs"];
        CHECK(textures.argumentIndex==3 && textures.arrayType.arrayLength==3 && textures.offset==24);
        CHECK(textures.arrayType.elementTextureReferenceType.textureType==MTLTextureType2D);
        MTLArgument *argument=nil;
        id<MTLArgumentEncoder> encoder=[f newArgumentEncoderWithBufferIndex:0 reflection:&argument];
        CHECK(encoder.encodedLength==224 && encoder.alignment==16 && [argument.name isEqual:@"args"]);
        CHECK([encoder newArgumentEncoderForBufferAtIndex:15].encodedLength==8);
        CHECK(![encoder newArgumentEncoderForBufferAtIndex:6]);
        CHECK([device newArgumentEncoderWithBufferBinding:b].encodedLength==224);
        CHECK([f newArgumentEncoderWithBufferIndex:1].encodedLength==32);
        CHECK(![f newArgumentEncoderWithBufferIndex:2]);
        lib=library(device,dir,@"mesh_groups.bc");
        CHECK([lib newFunctionWithName:@"mg_object"].functionType==MTLFunctionTypeObject);
        CHECK([lib newFunctionWithName:@"mg_mesh"].functionType==MTLFunctionTypeMesh);
        CHECK([lib newFunctionWithName:@"mg_fragment"].functionType==MTLFunctionTypeFragment);
        puts("reflection: patch attributes, constants, buffer layout, nested arguments and mesh stages passed");
    }
    return 0;
}
