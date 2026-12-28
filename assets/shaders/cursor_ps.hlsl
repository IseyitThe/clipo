// Copy the duplicated desktop frame and composite the mouse cursor on top.
// Desktop Duplication returns the pointer separately from the desktop image.
Texture2D<float4> Src : register(t0);
Texture2D<float4> CursorAlpha : register(t1);
Texture2D<float4> CursorXor : register(t2);

cbuffer CursorParams : register(b0) {
    int4 CursorRect; // x, y, width, height in monitor pixels
};

float4 PSMain(float4 pos : SV_Position) : SV_Target {
    int2 p = int2(pos.xy);
    float4 color = Src.Load(int3(p, 0));
    color.a = 1.0;
    int2 local = p - CursorRect.xy;
    if (local.x >= 0 && local.y >= 0 && local.x < CursorRect.z && local.y < CursorRect.w) {
        float4 alpha = CursorAlpha.Load(int3(local, 0));
        color.rgb = lerp(color.rgb, alpha.rgb, alpha.a);
        float4 xor = CursorXor.Load(int3(local, 0));
        if (xor.a > 0.5) {
            uint3 base = uint3(round(color.rgb * 255.0));
            uint3 mask = uint3(round(xor.rgb * 255.0));
            color.rgb = float3(base ^ mask) / 255.0;
        }
    }
    return color;
}
