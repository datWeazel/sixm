#ifndef LEONIDA_TABLES_H
#define LEONIDA_TABLES_H
#include "types.h"

#if DUO_MENU
#define TBL_KEEP , used
#else
#define TBL_KEEP /* only the tables something still reads */
#endif
typedef struct OutfitNameRow { uint32_t hash, u_04; uint16_t text_offset, u_0a; } OutfitNameRow;
_Static_assert(sizeof(OutfitNameRow) == 12, "outfit name row size");
_Static_assert(offsetof(OutfitNameRow, text_offset) == 8, "outfit name text offset");
typedef struct ModelRow { uint32_t text_offset, label_hash, u_08, u_0c, u_10, u_14; } ModelRow;
_Static_assert(sizeof(ModelRow) == 24, "model row size");
_Static_assert(offsetof(ModelRow, label_hash) == 4, "model label hash");
typedef struct VehicleClassRow { uint16_t first, count; uint32_t text_offset; } VehicleClassRow;
_Static_assert(sizeof(VehicleClassRow) == 8 && offsetof(VehicleClassRow, text_offset) == 4, "vehicle class layout");
typedef struct VehicleRow { uint32_t u_00, u_04, hash; uint16_t u_0c, text_offset; } VehicleRow;
_Static_assert(sizeof(VehicleRow) == 16 && offsetof(VehicleRow, text_offset) == 14, "vehicle layout");
typedef struct VehicleCategoryRow { uint32_t hash; uint16_t name_offset; uint8_t group, u_07; } VehicleCategoryRow;
_Static_assert(sizeof(VehicleCategoryRow) == 8 && offsetof(VehicleCategoryRow, name_offset) == 4, "vehicle category layout");
typedef struct WardrobeCategoryRow { uint32_t text_offset, u_04, u_08, u_0c, u_10; } WardrobeCategoryRow;
_Static_assert(sizeof(WardrobeCategoryRow) == 20, "wardrobe category layout");
typedef struct GfxAnimRow { const char *name, *class_name, *url; uint16_t unknown, width, height, padding; float duration, x, y, draw_width, draw_height; uint32_t trailing; } GfxAnimRow;
_Static_assert(sizeof(GfxAnimRow) == 56 && offsetof(GfxAnimRow, x) == 0x24, "animation layout");
typedef struct BlipSpriteRow { uint32_t id, texture, overlay, u_0c; const char *name; } BlipSpriteRow;
_Static_assert(sizeof(BlipSpriteRow) == 24 && offsetof(BlipSpriteRow, name) == 16, "blip sprite layout");
typedef struct WeatherRow { const char *name; uint32_t hash, u_0c; } WeatherRow;
_Static_assert(sizeof(WeatherRow) == 16 && offsetof(WeatherRow, hash) == 8, "weather layout");
typedef struct ItemNamedHash { uint32_t hash, unknown; const char *name; } ItemNamedHash;
_Static_assert(sizeof(ItemNamedHash) == 16 && offsetof(ItemNamedHash, name) == 8, "named hash layout");
typedef struct WaterLookRow { float u_00, u_04, u_08, u_0c, u_10, u_14; } WaterLookRow;
_Static_assert(sizeof(WaterLookRow) == 24, "water look layout");
typedef struct EspRgbRow { uint8_t r, g, b; } EspRgbRow;
_Static_assert(sizeof(EspRgbRow) == 3, "ESP RGB layout");
typedef struct IconTintRow { uint64_t icon_index; double values[8]; } IconTintRow;
_Static_assert(sizeof(IconTintRow) == 72 && offsetof(IconTintRow, values) == 8, "icon tint layout");
typedef struct TintTriple { double r, g, b; } TintTriple;
_Static_assert(sizeof(TintTriple) == 24, "tint triple layout");

extern const PlaceRow kPlaces[1550];
extern const PlaceRow kSecrets[566];
extern const WordRow kWdWords[442];
extern const NameRow kWdNames[7236];
extern const OutfitNameRow kOutfitNames[1404];
extern const uint16_t kIconW[7];
extern const uint64_t kIconTxd[7];
extern const uint32_t kShopCatHasLabel[4];
extern const uint32_t kShopCatGeneric[4];
extern const uint32_t kMenuSound[7];
extern const uint32_t GTA6_HUD_SOUNDS[68];
extern const uint32_t kPaintCat[5];
extern const uint32_t kPaintLayers[5];
extern const uint32_t kWdGroupOff[11];
extern const uint32_t kWxWindHash[7];
extern const uint32_t GTA6_CTL_DPAD_UP[21];
extern const uint32_t GTA6_CTL_DPAD_DOWN[16];
extern const uint32_t GTA6_CTL_DPAD_LEFT[34];
extern const uint32_t GTA6_CTL_DPAD_RIGHT[38];
extern const uint32_t GTA6_CTL_SQUARE[58];
extern const uint32_t GTA6_CTL_CIRCLE[47];
extern const uint32_t GTA6_CTL_CROSS[54];
extern const uint64_t dbg_sample_bufs[2];
extern const uint32_t create_ped_k15c[4];
extern const uint32_t wd_label_kTags[3];
extern const uint32_t kBsCat[39];
extern const WaterLookRow kWaterLookV[11];
extern const float esp_tick_kCos[17];
extern const EspRgbRow kEspRgb[9];
extern const IconTintRow icons_style_tint[3];
extern const TintTriple pm_init_tint[2];
extern const ModelRow kModels[1664];
extern const CategoryRow kPlaceCats[48];
extern const CategoryRow kSecretCats[26];
extern const CategoryRow kModelCats[17];
extern const VehicleClassRow kVehClass[24];
extern const VehicleRow kVeh[327];
extern const VehicleCategoryRow kVehCat[111];
extern const WardrobeCategoryRow kWdCats[515];
extern const EffectRow kPostFxA[196];
extern const EffectRow kPostFxB[173];
extern const EffectRow kPostFxC[8];
extern const char *const kIconUrl[7];
extern const char *const icons_style_mul[8];
extern const char *const pm_init_url[2];
extern const char kWdText[12420];
extern const char kWdNameText[137544];
extern const char kPlaceText[36090];
extern const char kSecretText[20164];
extern const char kVehText[786];
extern const char kModelText[33244];
extern const char kVehCatNames[1366];
extern const char kPostFxText[8358];
extern const char kOutfitNameText[19035];
extern const GfxAnimRow kAnims[36];
extern const ImageDictRow kImgDicts[54];
extern const ImageTextureRow kImgTex[887];
extern const BlipSpriteRow gta6_blip_sprites[1609];
extern const WeatherRow kWeather[14];
extern const ItemNamedHash kWheelType[5];
extern const ItemNamedHash kVehGroup[7];
extern const char *const kItemShades[4];
extern const char *const esp_skel_of_kSkip[11];
extern const EffectList kFxLists[3];
extern const MenuPage kPages[45];
extern const MenuItem kMain[6];
extern const MenuItem kDebug[10];
extern const MenuItem kPreview[14];
extern const MenuItem kNested[2];
extern const MenuItem kTextures[3];
extern const MenuItem kTeleport[11];
extern const MenuItem kPlayer[]; /* M15b52: 3 or 15 rows (DUO_LOCAL_COOP) */
extern const MenuItem kNotify[15];
extern const MenuItem kEsp[19];
extern const MenuItem kWorld[3];
extern const MenuItem kWeatherPage[19];
extern const MenuItem kTime[15];
extern const MenuItem kMisc[1];
extern const MenuItem kPostFx[9];
extern const MenuItem kWater[3];
extern const MenuItem kVehicle[11];
extern const MenuItem kVehPaint[12];
extern const char *const kQuality[4];
extern const char *const kSeats[2];
extern const char *const kEspCol[9];
extern const char *const kWxWind[7];
extern const char *const kWxClouds[10];
extern const char *const kWaterLook[11];
extern const char *const kRgbZone[6];
extern const char *const kWdSex[3];
extern const char *const kPaintFam[16];

#endif
