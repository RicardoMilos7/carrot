// Original CC0 geometry. Regenerate offline with the verified Google draco3d@1.5.7 npm archive.
// node draco.cjs /absolute/path/to/extracted/draco3d/package
// Archive integrity: sha512-m6WCKt/erDXcw+70IJXnG7M3awwQPAsZvJGX5zY7beBqpELw6RDGkYVU0W43AFxye4pDZ5i2Lbyc/NNGqwjUVQ==
// The fixture's uncompressed control comes from Google's independent decoder, not Carrot's provider.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const sdk = require(path.resolve(process.argv[2], "draco3d.js"));
assert.equal(require(path.resolve(process.argv[2], "package.json")).version, "1.5.7");

const position = ["POSITION", "POSITION", 3, 5126, false, [0,0,0, 1,0,0, 0,1,0, 1,1,0]];
const attributes = [
    position,
    ["NORMAL", "NORMAL", 3, 5126, false, [0,0,1, 0,0,1, 0,0,1, 0,0,1]],
    ["TEXCOORD_0", "TEX_COORD", 2, 5126, false, [0,0, 1,0, 0,1, 1,1]],
    ["COLOR_0", "COLOR", 3, 5121, true, [255,32,1, 1,255,32, 32,1,255, 255,255,32]],
];
const skin = [
    ["JOINTS_0", "GENERIC", 4, 5121, false, [0,1,0,0, 1,0,0,0, 0,1,0,0, 1,0,0,0]],
    ["WEIGHTS_0", "GENERIC", 4, 5126, false, [0.5,0.5,0,0, 1,0,0,0, 0.25,0.75,0,0, 1,0,0,0]],
];
const faces = [0,1,2,2,1,3];

function glb(doc, parts) {
    const bytes = Buffer.concat(parts);
    const padding = Buffer.alloc((-bytes.length) & 3);
    const bin = Buffer.concat([bytes,padding]);
    doc.buffers = [{byteLength: bytes.length}];
    const raw = Buffer.from(JSON.stringify(doc));
    const meta = Buffer.concat([raw,Buffer.alloc((-raw.length)&3,32)]);
    const head = Buffer.alloc(20);
    head.write("glTF"); head.writeUInt32LE(2,4); head.writeUInt32LE(28+meta.length+bin.length,8);
    head.writeUInt32LE(meta.length,12); head.write("JSON",16);
    const chunk=Buffer.alloc(8); chunk.writeUInt32LE(bin.length); chunk.write("BIN\0",4);
    return Buffer.concat([head,meta,chunk,bin]);
}

async function main() {
    const E=await sdk.createEncoderModule({});
    const D=await sdk.createDecoderModule({});
    for (const [label, gen, method, skinned, unindexed] of [
        ["draco-sequential", attributes, E.MESH_SEQUENTIAL_ENCODING, false, false],
        ["draco-edge", [...attributes,...skin], E.MESH_EDGEBREAKER_ENCODING, true, false],
        ["draco-flat", [position], E.MESH_SEQUENTIAL_ENCODING, false, false],
        ["draco-unindexed", attributes, E.MESH_EDGEBREAKER_ENCODING, false, true],
    ]) {
        const builder=new E.MeshBuilder(), mesh=new E.Mesh(), encoder=new E.Encoder(), encoded=new E.DracoInt8Array();
        builder.AddFacesToMesh(mesh, 2, new Uint32Array(faces));
        const ids={};
        for (const [semantic, type, parts, component, normalized, values] of gen) {
            const id=component===5121 ? builder.AddUInt8Attribute(mesh,E[type],4,parts,new Uint8Array(values))
                : builder.AddFloatAttributeToMesh(mesh,E[type],4,parts,new Float32Array(values));
            assert(id>=0); ids[semantic]=id;
            if (normalized) builder.SetNormalizedFlagForAttribute(mesh,id,true);
        }
        encoder.SetSpeedOptions(5,5);
        encoder.SetEncodingMethod(method);
        encoder.SetAttributeQuantization(E.POSITION,14);
        if (method===E.MESH_EDGEBREAKER_ENCODING) {
            encoder.SetAttributeQuantization(E.NORMAL,10);
            encoder.SetAttributeQuantization(E.TEX_COORD,12);
        }
        const size=encoder.EncodeMeshToDracoBuffer(mesh,encoded);
        assert(size>0,"official encoding failed");
        const compressed=Buffer.from(Array.from({length:size},(_,i)=>encoded.GetValue(i)&255));
        for (const obj of [encoded,encoder,mesh,builder]) E.destroy(obj);

        const decoder=new D.Decoder(), stream=new D.DecoderBuffer(), geometry=new D.Mesh();
        stream.Init(new Int8Array(compressed), compressed.length);
        const status=decoder.DecodeBufferToMesh(stream,geometry);
        assert(status.ok(),status.error_msg());
        const points=geometry.num_points(), corners=[];
        const face=new D.DracoInt32Array();
        for (let i=0;i<geometry.num_faces();++i) {
            assert(decoder.GetFaceFromMesh(geometry,i,face));
            for(let j=0;j<3;j++) corners.push(face.GetValue(j));
        }
        D.destroy(face);
        const drawOrder=unindexed?corners:Array.from({length:points},(_,i)=>i);
        const plainParts=[], views=[], accessors=[], named={};
        function add(bytes,component,count,kind,stride,normalized=false) {
            const offset=plainParts.reduce((sum,p)=>sum+p.length,0);
            views.push({buffer:0,byteOffset:offset,byteLength:bytes.length,...(stride?{byteStride:stride}:{})});
            plainParts.push(bytes,Buffer.alloc((-bytes.length)&3));
            accessors.push({bufferView:views.length-1,componentType:component,count,type:kind,...(normalized?{normalized:true}:{})});
            return accessors.length-1;
        }
        for(const [semantic,,parts,component,normalized] of gen) {
            const attr=decoder.GetAttributeByUniqueId(geometry,ids[semantic]);
            assert(attr.ptr && attr.num_components()===parts);
            const arr=component===5121?new D.DracoUInt8Array():new D.DracoFloat32Array();
            const ok=component===5121?decoder.GetAttributeUInt8ForAllPoints(geometry,attr,arr):decoder.GetAttributeFloatForAllPoints(geometry,attr,arr);
            assert(ok && arr.size()===points*parts);
            const width=component===5121?1:4, stride=(width*parts+3)&~3;
            const data=Buffer.alloc(drawOrder.length*stride);
            for(let row=0;row<drawOrder.length;row++) for(let c=0;c<parts;c++) {
                const v=arr.GetValue(drawOrder[row]*parts+c);
                if(width===1) data.writeUInt8(v,row*stride+c); else data.writeFloatLE(v,row*stride+c*4);
            }
            D.destroy(arr);
            named[semantic]=add(data,component,drawOrder.length,"VEC"+parts,stride,normalized);
        }
        let indices;
        if(!unindexed) {
            const data=Buffer.alloc(corners.length*2);
            corners.forEach((v,i)=>data.writeUInt16LE(v,i*2));
            indices=add(data,5123,corners.length,"SCALAR",0);
        }
        const prim={attributes:named,...(indices===undefined?{}:{indices})};
        const nodes=[{mesh:0}], roots=[0], extra={};
        if(skinned) {
            nodes[0].skin=0; nodes.push({name:"Joint 0"},{name:"Joint 1"}); roots.push(1,2);
            extra.skins=[{joints:[1,2]}];
        }
        const core={asset:{version:"2.0"},scene:0,scenes:[{nodes:roots}],nodes,meshes:[{primitives:[prim]}],
            bufferViews:views,accessors,...extra};
        fs.writeFileSync(path.join(__dirname,label+"-plain.glb"),glb(structuredClone(core),plainParts));
        const required=structuredClone(core);
        required.extensionsUsed=["KHR_draco_mesh_compression"]; required.extensionsRequired=["KHR_draco_mesh_compression"];
        required.bufferViews=[{buffer:0,byteLength:compressed.length}];
        required.accessors.forEach(a=>delete a.bufferView);
        required.meshes[0].primitives[0].extensions={KHR_draco_mesh_compression:{bufferView:0,attributes:ids}};
        fs.writeFileSync(path.join(__dirname,label+".glb"),glb(required,[compressed]));
        if(label==="draco-sequential") {
            const optional=structuredClone(core);
            const offset=plainParts.reduce((sum,p)=>sum+p.length,0);
            const view=optional.bufferViews.length;
            optional.bufferViews.push({buffer:0,byteOffset:offset,byteLength:compressed.length});
            optional.extensionsUsed=["KHR_draco_mesh_compression"];
            optional.meshes[0].primitives[0].extensions={KHR_draco_mesh_compression:{bufferView:view,attributes:ids}};
            fs.writeFileSync(path.join(__dirname,"draco-optional.glb"),glb(optional,[...plainParts,compressed]));
        }
        for(const obj of [status,geometry,stream,decoder]) D.destroy(obj);
        console.log(label,points,corners.length,compressed.length);
    }
}
main().catch(e=>{console.error(e);process.exitCode=1;});
