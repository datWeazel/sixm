/* Skeleton metadata cache recovered from the inlined ESP path. */
typedef struct EspSkeleton {
	const uint8_t* definition;
	const uint8_t* bones;
	uint16_t definition_count;
	int16_t count;
	int16_t head;
	uint16_t index[40];
	int8_t parent[40];
} EspSkeleton;
_Static_assert(sizeof(EspSkeleton) == 0x90, "ESP skeleton cache layout");

// inlined into script_hook @ 0x5164-0x527c, 0x58fe-0x594b, 0x5bb3-0x5f3d
static EspSkeleton* esp_skel_of(const uint8_t* skeleton)
{
	static EspSkeleton cache[16];
	static unsigned next;
	static const char* const* const kSkip = esp_skel_of_kSkip;
	const uint8_t* definition = *(const uint8_t* const*)(skeleton + 0x18);
	const uint8_t* pose = *(const uint8_t* const*)skeleton;
	unsigned pose_count = *(const uint32_t*)(skeleton + 0x1d8);
	if (!definition || !pose || pose_count - 1 >= 0xfff) return NULL;

	unsigned total = *(const uint16_t*)(definition + 0x6c);
	const uint8_t* bones = *(const uint8_t* const*)(definition + 0x28);
	for (unsigned i = 0; i < 16; ++i)
		if (cache[i].definition == definition && cache[i].bones == bones && cache[i].definition_count == total)
			return &cache[i];

	EspSkeleton* entry = &cache[next++ & 15];
	entry->definition = NULL;
	entry->count = 0;
	entry->head = -1;
	if (!bones || total > 2048) return NULL;

	for (unsigned i = 0; i < total && entry->count < 40; ++i) {
		const uint8_t* bone = bones + i * 0x50;
		const char* name = *(const char* const*)(bone + 0x30);
		if (!name || name[0] != 'S' || name[1] != 'K' || name[2] != 'E' || name[3] != 'L' || name[4] != '_') continue;
		bool skip = false;
		for (unsigned s = 0; s < sizeof(esp_skel_of_kSkip) / sizeof(esp_skel_of_kSkip[0]) && !skip; ++s) {
			for (const char* p = name; *p && !skip; ++p) {
				const char *a = p, *b = kSkip[s];
				while (*b && *a == *b) {
					++a;
					++b;
				}
				if (!*b) skip = true;
			}
		}
		if (skip) continue;
		int parent = *(const int16_t*)(bone + 0x46);
		int found = -1;
		for (unsigned depth = 0; parent >= 0 && (unsigned)parent < total && found < 0 && depth < 64; ++depth) {
			for (int j = 0; j < entry->count; ++j)
				if (entry->index[j] == (uint16_t)parent) found = j;
			parent = *(const int16_t*)(bones + (unsigned)parent * 0x50 + 0x46);
		}
		if (name[5] == 'H' && name[6] == 'e' && name[7] == 'a' && name[8] == 'd' && name[9] == '\0')
			entry->head = entry->count;
		entry->index[entry->count] = (uint16_t)i;
		entry->parent[entry->count] = (int8_t)found;
		++entry->count;
	}
	entry->definition = definition;
	entry->bones = bones;
	entry->definition_count = (uint16_t)total;
	return entry;
}

#include "offsets.h"

typedef struct EspVec {
	float x, y, z;
} EspVec;
typedef struct EspPoint {
	float x, y;
} EspPoint;
typedef struct EspView {
	EspVec position, forward, right, up;
	float scale_x, scale_y;
} EspView;

// inlined into script_hook @ 0x49bb-0x49d7 and 0x4af0-0x4b24
static float esp_sqrt(float x)
{
	float out;
	__asm__("vsqrtss %1, %1, %0" : "=x"(out) : "x"(x));
	return out;
}

// inlined into script_hook @ 0x4986-0x49b6, 0x4a61-0x4a88
static EspVec esp_extrapolate(const float* a, const float* b, float lead)
{
	return (EspVec){b[0] + lead * (b[0] - a[0]), b[1] + lead * (b[1] - a[1]), b[2] + lead * (b[2] - a[2])};
}

// inlined into script_hook @ 0x49a7-0x49d7 and 0x4aba-0x4b32
static EspVec esp_normalize(EspVec v)
{
	float n = v.x * v.x + v.y * v.y + v.z * v.z;
	float scale = n > 0.0001f ? 1.0f / esp_sqrt(n) : 1.0f;
	return (EspVec){v.x * scale, v.y * scale, v.z * scale};
}

// inlined into script_hook @ 0x4c61-0x4cd3, 0x59a8-0x5a35
static EspVec esp_world_point(const uint8_t* ped, float x, float y, float z)
{
	const float* m = (const float*)(ped + 0x40);
	float sx = (*(const float*)(ped + 0x5c) + 1.0f);
	float sz = (*(const float*)(ped + 0x6c) + 1.0f);
	x *= sx;
	y *= sx;
	z *= sz;
	return (EspVec){*(const int16_t*)(ped + 0x7c) * 32.0f + m[12] + x * m[0] + y * m[4] + z * m[8],
	                *(const int16_t*)(ped + 0x7e) * 32.0f + m[13] + x * m[1] + y * m[5] + z * m[9],
	                m[14] + x * m[2] + y * m[6] + z * m[10]};
}

// inlined into script_hook @ 0x4fe4-0x500b, 0x5a3b-0x5ae8
static bool esp_project(const EspView* view, EspVec world, EspPoint* point)
{
	EspVec d = {world.x - view->position.x, world.y - view->position.y, world.z - view->position.z};
	float depth = d.x * view->forward.x + d.y * view->forward.y + d.z * view->forward.z;
	if (depth > -0.2f) return false;
	g_espDepth = -depth;
	point->x = 0.5f - (d.x * view->right.x + d.y * view->right.y + d.z * view->right.z) * 0.5f * view->scale_x / depth;
	point->y = 0.5f + (d.x * view->up.x + d.y * view->up.y + d.z * view->up.z) * 0.5f * view->scale_y / depth;
	return true;
}

// inlined into script_hook @ 0x4847-0x60e2, 0x6246-0x625a
static void esp_tick(void)
{
	const float* kCos = esp_tick_kCos;
	uint8_t* local = *(uint8_t**)(uintptr_t)GAME_LOCAL_PED_POINTER;
	uint8_t* pool = *(uint8_t**)(uintptr_t)GAME_PED_POOL;
	uint32_t frame = *(uint32_t*)(uintptr_t)GAME_FRAME_BUFFER_INDEX;
	if (!local || !pool || frame >= 2 || !g_espOn) return;

	const uint8_t* current = (const uint8_t*)(uintptr_t)GAME_CAMERA_FRAME_BASE + frame * 0x730;
	const uint8_t* previous = (const uint8_t*)(uintptr_t)GAME_CAMERA_FRAME_BASE + (frame ^ 1u) * 0x730;
	const float* a = (const float*)(current + 0x60);
	const float* b = (const float*)(previous + 0x60);
	const float* ap = (const float*)(current + 0x70);
	const float* bp = (const float*)(previous + 0x70);
	float dx = bp[0] - ap[0], dy = bp[1] - ap[1], dz = bp[2] - ap[2];
	float lead = g_espAnchor ? 0.0f : (float)g_espLead * 0.1f;
	if (dx * dx + dy * dy + dz * dz > 25.0f || a[0] * b[0] + a[1] * b[1] + a[2] * b[2] < 0.9f) lead = 0.0f;
	EspView view = {
	    .position = esp_extrapolate(ap, bp, lead),
	    .forward = esp_normalize(esp_extrapolate(a, b, lead)),
	    .right = esp_normalize(esp_extrapolate((const float*)(current + 0x40), (const float*)(previous + 0x40), lead)),
	    .up = esp_normalize(esp_extrapolate((const float*)(current + 0x50), (const float*)(previous + 0x50), lead)),
	    .scale_x = *(const float*)(previous + 0x00),
	    .scale_y = *(const float*)(previous + 0x14)};
	uint32_t capacity = *(uint32_t*)(pool + 0x0c);
	g_espLeft = 0x172;
	if (capacity - 1 >= 0xfff) return;
	uint8_t* base = *(uint8_t**)pool;
	uint32_t stride = *(uint32_t*)(pool + 8);
	uint32_t* slots = *(uint32_t**)(pool + 0x20);
	uint8_t* states = *(uint8_t**)(uintptr_t)GAME_ENTITY_STATES;
	EspVec origin = esp_world_point(local, 0, 0, 0);
	uint8_t* nearest[40];
	float distances[40];
	unsigned count = 0;
	float range = (float)g_espDist;
	for (uint32_t i = 0; i < capacity; ++i) {
		if (!slots || (~slots[i] & 0x1ffff) || !base) continue;
		uint8_t* ped = base + (uintptr_t)stride * i;
		if (ped == local) continue;
		uint8_t* model = *(uint8_t**)(ped + 0x20);
		if (!model || (!g_espAnimals && *(uint32_t*)(model + 0x264) != GAME_HUMAN_MODEL_TYPE)) continue;
		if (!g_espDead && states && (uint8_t)(states[*(uint32_t*)(ped + 0x9c) & 0x1ffff] - 5) < 2) continue;
		EspVec p = esp_world_point(ped, 0, 0, 0);
		float x = p.x - origin.x, y = p.y - origin.y, z = p.z - origin.z;
		float d = x * x + y * y + z * z;
		if (d > range * range || (count == 40 && d >= distances[39])) continue;
		unsigned j = count < 40 ? count++ : 39;
		while (j && distances[j - 1] > d) {
			distances[j] = distances[j - 1];
			nearest[j] = nearest[j - 1];
			--j;
		}
		distances[j] = d;
		nearest[j] = ped;
	}

	for (unsigned n = 0; n < count; ++n) {
		uint8_t* ped = nearest[n];
		g_espOrg = -1;
		if (g_espAnchor) {
			EspVec p = esp_world_point(ped, 0, 0, 0);
			EspPoint screen;
			if (esp_project(&view, p, &screen)) {
				uint32_t active = *(uint32_t*)(uintptr_t)GAME_FRAME_BUFFER_INDEX;
				uint32_t* used = (uint32_t*)(uintptr_t)(GAME_ESP_ANCHOR_COUNT + active * 0x410);
				uint32_t slot_index = *used;
				/* the original resets the anchor index again here (0x503b) */
				g_espOrg = -1;
				if (g_espAnchor && active < 2) {
					if (slot_index < 32) {
						float* slot = (float*)(uintptr_t)(GAME_ESP_ANCHOR_BUFFER + active * 0x410 + slot_index * 0x20);
						slot[0] = p.x;
						slot[1] = p.y;
						slot[2] = p.z;
						slot[3] = 0.0f;
						slot[4] = 0;
						slot[5] = 0;
						slot[6] = 0;
						slot[7] = 0;
						g_espOrgXY[0] = screen.x;
						g_espOrgXY[1] = screen.y;
						*used = slot_index + 1;
						g_espOrg = (int32_t)slot_index;
					}
				}
			}
		}
		EspSkeleton* skel = NULL;
		uint8_t* pose = NULL;
		uint32_t pose_count = 0;
		if (ped[0xb0] & 0x10) {
			void** vtable = *(void***)ped;
			uint8_t* s = ((uint8_t* (*)(void*))vtable[0xb0 / 8])(ped);
			if (s) {
				skel = esp_skel_of(s);
				if (skel) {
					pose = *(uint8_t**)s;
					pose_count = *(uint32_t*)(s + 0x1d8);
				}
			}
		}
		EspPoint points[40];
		bool valid[40];
		float head_depth = 1.0f;
		float top = 9, left = 9, right = -9, bottom = -9;
		unsigned visible = 0;
		if (skel && skel->count > 0) {
			const int16_t* map = (const int16_t*)(pose + (uintptr_t)pose_count * 0x60 + 0x30);
			const uint8_t* matrices = pose + (uintptr_t)pose_count * 0x30;
			for (int i = 0; i < skel->count; ++i) {
				valid[i] = false;
				int index = map[skel->index[i]];
				if (index < 0 || (unsigned)index >= pose_count) continue;
				const float* translation = (const float*)(matrices + (uintptr_t)index * 0x30 + 0x40);
				EspVec p = esp_world_point(ped, translation[0], translation[1], translation[2]);
				valid[i] = esp_project(&view, p, &points[i]);
				if (i == skel->head) head_depth = g_espDepth;
				if (!valid[i]) continue;
				++visible;
				if (points[i].y < top) top = points[i].y;
				if (points[i].x < left) left = points[i].x;
				if (points[i].x > right) right = points[i].x;
				if (points[i].y > bottom) bottom = points[i].y;
			}
		}
		bool fallback = !skel || visible < 4;
		if (fallback) {
			EspPoint feet, head;
			if (!esp_project(&view, esp_world_point(ped, 0, 0, -1.0f), &feet) ||
			    !esp_project(&view, esp_world_point(ped, 0, 0, 0.9f), &head))
				continue;
			float half_width = (feet.y - head.y) * 0.22f * 0.5625f;
			float center = (feet.x + head.x) * 0.5f;
			top = head.y;
			bottom = feet.y;
			left = center - half_width;
			right = center + half_width;
		} else {
			float height = bottom - top;
			top -= height * 0.11f + 0.004f;
			bottom += height * 0.05f + 0.004f;
			float padding = height * 0.07f * 0.5625f + 0.004f;
			left -= padding;
			right += padding;
		}
		if (top > 1.5f || left > 1.5f || right < -0.5f || bottom < -0.5f) continue;
		if (g_espVisible && (top > 1.0f || left > 1.0f || right < 0.0f || bottom < 0.0f)) continue;
		if (g_espLines) esp_line(0.5f, 1.04f, (left + right) * 0.5f, bottom, g_espColLine, 0xaa);
		if (g_espBox) {
			esp_line(left, top, right, top, g_espColBox, 0xff);
			esp_line(right, top, right, bottom, g_espColBox, 0xff);
			esp_line(right, bottom, left, bottom, g_espColBox, 0xff);
			esp_line(left, bottom, left, top, g_espColBox, 0xff);
		}
		/* A skeleton with fewer than four projected bones still supplies
		 * its valid joints when the fallback rectangle is on screen. */
		if (!skel || (!g_espBones && !g_espHead) || skel->count + 16 > g_espLeft) continue;
		int head = skel->head;
		int parent = head < 0 ? -1 : skel->parent[head];
		bool drew_head = false;
		EspPoint neck = {0, 0};
		if (head >= 0 && parent >= 0 && g_espHead && valid[head] && valid[parent]) {
			float dx = (points[head].x - points[parent].x) * 1.7777778f;
			float dy = points[head].y - points[parent].y;
			float length = esp_sqrt(dx * dx + dy * dy);
			float radius = view.scale_y * 0.055f / head_depth;
			if (length > 0.0001f && radius > 0.0015f) {
				dx /= length;
				dy /= length;
				float cx = points[head].x + radius * dx * 0.7272727f * 0.5625f;
				float cy = points[head].y + radius * dy * 0.7272727f;
				int step = radius <= 0.012f ? 2 : 1;
				for (int i = 0; i < 16; i += step) {
					int end = i + step;
					esp_line(cx + radius * 0.5625f * kCos[i], cy + radius * kCos[(i + 12) & 15],
					         cx + radius * 0.5625f * kCos[end], cy + radius * kCos[(end + 12) & 15], g_espColBone,
					         0xff);
				}
				neck.x = cx - radius * dx * 0.5625f;
				neck.y = cy - radius * dy;
				drew_head = true;
			}
		}
		if (g_espBones) {
			for (int i = 0; i < skel->count && g_espBones; ++i) {
				int p = skel->parent[i];
				if (p < 0 || !valid[i] || !valid[p]) continue;
				EspPoint from = i == head && drew_head ? neck : points[i];
				esp_line(from.x, from.y, points[p].x, points[p].y, g_espColBone, 0xff);
			}
		}
	}
}
