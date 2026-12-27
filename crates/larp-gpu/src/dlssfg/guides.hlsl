cbuffer Constants : register(b0) {
    row_major float4x4 clip_to_near;
    row_major float4x4 near_to_before;
    float4 part;
    uint2 size;
    float2 to_pixels;
    uint inverted;
    uint remembered;
};
Texture2D<float> depth : register(t0);
Texture2D<float2> motion : register(t1);
Texture2D<float4> picture : register(t2);
Texture2D<float> light_now : register(t3);
Texture2D<float> light_before : register(t4);
Texture2D<float4> found : register(t5);
Texture2D<float4> movers : register(t6);
Texture2D<float4> in_column : register(t7);
Texture2D<float4> nearest_mover : register(t8);
Texture2D<float> evidence : register(t9);
Texture2D<float> carried : register(t10);
RWTexture2D<float> one : register(u0);
RWTexture2D<float2> two : register(u1);
RWTexture2D<float4> four : register(u2);
SamplerState linear_clamp : register(s0);

static const int TILE = 8;
static const int REACH = 12;
static const float MOVES = 1.0;
static const float FARTHEST = 160.0;
static const float TOLD = 0.02;
static const float HOLDS = 0.25;
static const float FALLS = 0.08;
static const float RAIN = -2.0;
static const int2 RING[16] = {
    int2(5, 0), int2(5, 2), int2(4, 4), int2(2, 5), int2(0, 5), int2(-2, 5), int2(-4, 4), int2(-5, 2),
    int2(-5, 0), int2(-5, -2), int2(-4, -4), int2(-2, -5), int2(0, -5), int2(2, -5), int2(4, -4), int2(5, -2)
};

struct Point {
    float2 uv;
    float distance;
    float3 place;
    float2 still;
};

float2 uv_of(float4 clip) {
    return clip.xy / clip.w * float2(0.5, -0.5) + 0.5;
}

Point point_at(int2 at, float d) {
    Point p;
    p.uv = (float2(at) + 0.5) / float2(size);
    float4 near = mul(float4(p.uv.x * 2.0 - 1.0, 1.0 - p.uv.y * 2.0, d, 1.0), clip_to_near);
    p.distance = 1.0 / max(near.w, 1e-6);
    p.place = near.xyz * p.distance;
    p.still = (uv_of(mul(float4(p.place, 1.0), near_to_before)) - p.uv) * float2(size);
    return p;
}

int2 tiles() {
    return int2((size + TILE - 1) / TILE);
}

[numthreads(8, 8, 1)]
void light(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    float2 uv = part.xy + (float2(id.xy) + 0.5) / float2(size) * part.zw;
    float2 off = 0.25 / float2(size) * part.zw;
    float3 c = picture.SampleLevel(linear_clamp, uv + off * float2(-1, -1), 0).rgb
             + picture.SampleLevel(linear_clamp, uv + off * float2(1, -1), 0).rgb
             + picture.SampleLevel(linear_clamp, uv + off * float2(-1, 1), 0).rgb
             + picture.SampleLevel(linear_clamp, uv + off * float2(1, 1), 0).rgb;
    one[id.xy] = dot(c, float3(0.2627, 0.678, 0.0593) * 0.25);
}

bool moves(int2 at, Point p) {
    float2 relative = motion[at] * to_pixels - p.still;
    return dot(relative, relative) >= MOVES * MOVES;
}

bool falls(Point p, float2 told) {
    float2 was = p.uv + told / float2(size);
    float2 target = float2(was.x * 2.0 - 1.0, 1.0 - was.y * 2.0);
    float4 c = mul(float4(p.place, 1.0), near_to_before);
    float4 up = near_to_before[2];
    float2 along = up.xy - target * up.w;
    float height = dot(along, target * c.w - c.xy) / max(dot(along, along), 1e-9);
    if (height < FALLS) return false;
    float2 miss = (uv_of(c + height * up) - was) * float2(size);
    float2 relative = told - p.still;
    return dot(miss, miss) < 0.25 * dot(relative, relative);
}

bool drop(int2 at, Point p) {
    float2 told = motion[at] * to_pixels;
    if (!falls(p, told)) return false;
    float2 relative = told - p.still;
    int alike = 0;
    for (int i = 0; i < 16; i++) {
        int2 o = clamp(at + RING[i], 0, int2(size) - 1);
        float2 apart = motion[o] * to_pixels - told;
        if (dot(apart, apart) < 0.25 * dot(relative, relative) && abs(point_at(o, depth[o]).distance - p.distance) < 0.2 * p.distance) alike++;
    }
    return alike <= 4;
}

float3 velocity(uint2 at) {
    if (any(at >= size)) return 0;
    Point p = point_at(int2(at), depth[at]);
    if (p.distance > FARTHEST) return 0;
    float2 told = motion[at] * to_pixels;
    float2 relative = told - p.still;
    if (dot(relative, relative) < MOVES * MOVES || drop(int2(at), p)) return 0;
    float2 was = p.uv + told / float2(size);
    float2 target = float2(was.x * 2.0 - 1.0, 1.0 - was.y * 2.0);
    float4 c = mul(float4(p.place, 1.0), near_to_before);
    float4x4 m = near_to_before;
    float a = m[0][0] - target.x * m[0][3];
    float b = m[1][0] - target.x * m[1][3];
    float e = m[0][1] - target.y * m[0][3];
    float f = m[1][1] - target.y * m[1][3];
    float det = a * f - b * e;
    if (abs(det) < 0.03) return 0;
    float2 rhs = c.xy - target * c.w;
    return float3(float2(rhs.x * f - b * rhs.y, a * rhs.y - e * rhs.x) / det, p.distance);
}

groupshared float3 moving[16];

[numthreads(4, 4, 1)]
void find(uint3 id : SV_DispatchThreadID, uint3 group : SV_GroupID, uint i : SV_GroupIndex) {
    moving[i] = velocity(id.xy * 2 + ((id.yx & 1) != 0));
    GroupMemoryBarrierWithGroupSync();
    if (i != 0) return;
    float3 sum = 0;
    float count = 0;
    for (uint k = 0; k < 16; k++) {
        if (moving[k].z > 0) {
            sum += moving[k];
            count += 1;
        }
    }
    four[group.xy] = count >= 2 ? float4(sum / count, count) : 0;
}

[numthreads(8, 8, 1)]
void settle(uint3 id : SV_DispatchThreadID) {
    int2 at = int2(id.xy);
    int2 last = tiles() - 1;
    if (any(at > last)) return;
    float4 own = found[at];
    if (own.w > 0) {
        float2 near[25];
        int count = 0;
        for (int y = -2; y <= 2; y++) {
            for (int x = -2; x <= 2; x++) {
                int2 o = at + int2(x, y) * 2;
                if (any(o < 0) || any(o > last)) continue;
                float4 m = found[o];
                if (m.w > 0 && abs(m.z - own.z) < max(3.0, 0.1 * own.z)) near[count++] = m.xy;
            }
        }
        float least = 1e9;
        for (int i = 0; i < count; i++) {
            float sum = 0;
            for (int j = 0; j < count; j++) sum += length(near[i] - near[j]);
            if (sum < least) {
                least = sum;
                own.xy = near[i];
            }
        }
    }
    four[at] = own;
}

[numthreads(8, 8, 1)]
void column(uint3 id : SV_DispatchThreadID) {
    int2 last = tiles() - 1;
    if (any(int2(id.xy) > last)) return;
    float4 best = 0;
    for (int i = 0; i <= 2 * REACH; i++) {
        int dy = (i & 1) != 0 ? (i + 1) / 2 : -i / 2;
        int y = int(id.y) + dy;
        if (y < 0 || y > last.y) continue;
        float4 m = movers[int2(id.x, y)];
        if (m.w > 0) {
            best = float4(m.xyz, dy + 64);
            break;
        }
    }
    four[id.xy] = best;
}

[numthreads(8, 8, 1)]
void row(uint3 id : SV_DispatchThreadID) {
    int2 last = tiles() - 1;
    if (any(int2(id.xy) > last)) return;
    float4 best = 0;
    float least = 1e9;
    for (int dx = -REACH; dx <= REACH; dx++) {
        int x = int(id.x) + dx;
        if (x < 0 || x > last.x) continue;
        float4 m = in_column[int2(x, id.y)];
        if (m.w == 0) continue;
        float cost = dx * dx + (m.w - 64) * (m.w - 64);
        if (cost < least) {
            least = cost;
            best = float4(m.xyz, 1);
        }
    }
    four[id.xy] = best;
}

bool carrier(int2 at, Point p, out float2 shift) {
    shift = 0;
    float4 m = nearest_mover[at >> 3];
    if (m.w == 0 || p.distance > FARTHEST || abs(p.distance - m.z) > max(5.0, 0.15 * m.z)) return false;
    float4 c = mul(float4(p.place - float3(m.xy, 0), 1.0), near_to_before);
    if (c.w < 0.05) return false;
    shift = (uv_of(c) - p.uv) * float2(size);
    return dot(shift, shift) >= HOLDS * HOLDS * dot(p.still, p.still);
}

float differs(int2 at, float2 shift) {
    float sum = 0;
    for (int y = -1; y <= 1; y++) {
        for (int x = -1; x <= 1; x++) {
            int2 o = clamp(at + int2(x, y) * 2, 0, int2(size) - 1);
            float2 was = (float2(o) + 0.5 + shift) / float2(size);
            sum += abs(light_now[o] - light_before.SampleLevel(linear_clamp, was, 0));
        }
    }
    return sum / 9.0;
}

[numthreads(8, 8, 1)]
void weigh(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    int2 at = int2(id.xy);
    float told = 0;
    if (nearest_mover[at >> 3].w > 0) {
        Point p = point_at(at, depth[at]);
        float2 shift;
        if (!moves(at, p) && carrier(at, p, shift)) {
            float still = differs(at, p.still);
            float carry = differs(at, shift);
            if (min(still, carry) <= 0.5 * max(still, carry)) told = still - carry;
        }
    }
    one[at] = told;
}

float told_at(int2 at) {
    return evidence[clamp(at, 0, int2(size) - 1)];
}

[numthreads(8, 8, 1)]
void choose(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    int2 at = int2(id.xy);
    float vote = 0;
    Point p = point_at(at, depth[at]);
    if (moves(at, p)) {
        vote = drop(at, p) ? RAIN : -1;
    } else if (nearest_mover[at >> 3].w > 0) {
        float2 shift;
        float own = evidence[at];
        if (own > TOLD) {
            vote = 1;
        } else if (own > -TOLD && carrier(at, p, shift)) {
            float2 path = shift - p.still;
            int steps = clamp(int(ceil(length(path) / 2.0)), 1, 24);
            for (int i = 1; i <= steps && vote == 0; i++) {
                int2 o = int2(round(path * float(i) / float(steps)));
                if (max(told_at(at + o), told_at(at - o)) > TOLD) vote = 1;
            }
        }
    }
    one[at] = vote;
}

bool agreed(int2 at) {
    float votes = 0;
    float held = 0;
    for (int y = -2; y <= 2; y++) {
        for (int x = -2; x <= 2; x++) {
            float vote = carried[clamp(at + int2(x, y) * 2, 0, int2(size) - 1)];
            if (vote < 0) continue;
            votes += 1;
            held += vote;
        }
    }
    return held * 2 > votes;
}

bool rains(int2 at) {
    return remembered != 0u && carried[at] <= RAIN;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= size)) return;
    int2 at = int2(id.xy);
    int2 nearest = at;
    bool dry = !rains(at);
    bool seen = dry;
    for (int reach = 1; reach <= 4 && (reach == 1 || !seen); reach++) {
        for (int i = 0; i < 9; i++) {
            int2 other = clamp(at + (int2(i % 3, i / 3) - 1) * reach, 0, int2(size) - 1);
            if (rains(other)) continue;
            if (!seen || (inverted != 0u ? depth[other] > depth[nearest] : depth[other] < depth[nearest])) nearest = other;
            seen = true;
        }
    }
    float best = depth[nearest];
    float2 given = motion[nearest];
    if (remembered != 0u && nearest_mover[at >> 3].w > 0 && !moves(nearest, point_at(nearest, best))) {
        float own = dry ? depth[at] : best;
        Point p = point_at(at, own);
        float2 shift;
        if (carrier(at, p, shift) && agreed(at)) {
            given = shift / to_pixels;
            best = own;
        }
    }
    one[at] = best;
    two[at] = given;
}
