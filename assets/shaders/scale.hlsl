// Fullscreen triangle that copies the source texture to the output render
// target with bilinear filtering. Used to scale Windows Graphics Capture
// frames on the GPU before handing them to the Media Foundation encoder.
struct VSOut {
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
};

VSOut VSMain(uint id : SV_VertexID) {
    float2 uv = float2((id << 1) & 2, id & 2);
    VSOut o;
    o.uv = uv;
    o.pos = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return o;
}

Texture2D<float4> Src : register(t0);
SamplerState Samp : register(s0);

float4 PSMain(VSOut i) : SV_Target {
    return Src.Sample(Samp, i.uv);
}
