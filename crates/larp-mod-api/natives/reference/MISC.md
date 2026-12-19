# MISC

| hash | name | signature | status | notes |
|---|---|---|---|---|
| EC53DB2D723600CC | _REQUEST_STORY_RESUME | void _REQUEST_STORY_RESUME(uint32_t mode) | ours | title+0x3C0F4D0 -> 0x2AFE990. Live 2026-12-12: with joaat('STORY000_RESUME') = 0x1DE05EB0 the title loads the story's mode again from the last save (about 15 to 20 s), as Load Game in the pause menu does; any other value is refused. Answers nothing (0) when it works. The mode's content is applied anew. Until the loading screen has come and gone there is no script world: other natives can fault (DOES_BLIP_EXIST did). |
| 47B44F3D493AC37E | _IS_WORLD_SYSTEM_ENABLED | bool _IS_WORLD_SYSTEM_ENABLED(Hash name) | untested | Static only, title+0x3CD20F0. Whether the named world system is in the set _SET_WORLD_SYSTEM_ENABLED keeps. |
| 6DA2FD9E44C7B556 | _SET_WORLD_SYSTEM_ENABLED | void _SET_WORLD_SYSTEM_ENABLED(Hash name, bool on) | untested | Static only, title+0x3CD75A0. Switches a named world system (joaat of names in the story script, e.g. 'ATMs' 0x1C7A8485, 'Rentals' 0x2C71251F) on or off for the calling script: true adds a (script id, name) pair and the name to the set of systems on; false drops the caller's pair and the name unless another script holds it. A script that ends drops its pairs. FasterMP's empty world switches ATMs and Rentals off (#640). |
| 3BD7DA745495FB31 | GET_LINE_PLANE_INTERSECTION | bool GET_LINE_PLANE_INTERSECTION(Vector3 p0, Entity p1, Entity p2, Entity p3, Any p4) | db | title+0x3e82560 |
| 075570F6E288FDC5 |  | slots `i` -> `-` |  | title+0x3e825e0 |
| 9E1672BF38BA217A |  | slots `i i` -> `-` |  | title+0x3e82630 |
| 428C3B6501DBFE54 |  | slots `i` -> `q` |  | title+0x3e82680 |
| 55DF89ED587EA8DF |  | slots `v f` -> `q` |  | title+0x3e826e0 |
| F7BDEBD95D2A5D9D | _ADD_DISPATCH_SPAWN_BLOCKING_AREA | int _ADD_DISPATCH_SPAWN_BLOCKING_AREA(int p0) | db | title+0x3e82750 |
| 8575899695989DB0 |  | slots `i q` -> `q` |  | title+0x3e827b0 |
| 702229C7017811F7 |  | slots `i q` -> `q` |  | title+0x3e82810 |
| 3E3C457F9E0D201B |  | slots `i i q` -> `q` |  | title+0x3e82870 |
| 2E89A454BD6A8373 |  | slots `-` -> `q` | stub | title+0x3e828d0 |
| 58B086DFD377A745 |  | slots `i` -> `-` |  | title+0x3e82920 |
| 860915E7CDEAC891 | SET_THIS_SCRIPT_CAN_BE_PAUSED | void SET_THIS_SCRIPT_CAN_BE_PAUSED(bool p0) | db | title+0x3e82970 |
| CB938A84ADA7AA53 |  | slots `v i q i` -> `q` |  | title+0x3e829c0 |
| 33E80177B03DA5B6 |  | slots `v q i i` -> `q` |  | title+0x3e82a30 |
| 1CBAF3CD83359F0E |  | slots `-` -> `-` | stub | title+0x3e82ab0 |
| CCDE4ED762A365A5 |  | slots `q q` -> `q` |  | title+0x3e82af0 |
| 6FD10A05F266475D |  | slots `i i` -> `q` |  | title+0x3e82b70 |
| 15882A4EC477D569 | CLEAR_AREA | void CLEAR_AREA(Vector3 p0, float p1, Any p2) | db | title+0x3e82f40 |
| DE5E897C76041647 |  | slots `q q i` -> `-` |  | title+0x3e82fa0 |
| 9001C33C7F5C670E | CLEAR_OVERRIDE_WEATHER | void CLEAR_OVERRIDE_WEATHER() | db | title+0x3e830b0 |
| 3A650F2D87854D7D |  | slots `v` -> `-` |  | title+0x3e830f0 |
| 769471CF0B53E802 |  | slots `v` -> `-` |  | title+0x3e83150 |
| 3A56D3FE817FF82F |  | slots `-` -> `-` |  | title+0x3e831b0 |
| 0E31A388B1913533 |  | slots `q q i` -> `-` |  | title+0x3e831f0 |
| C681A377D032AD75 | _CLEAR_VOLUME_AREA | void _CLEAR_VOLUME_AREA(int p0, Any p1) | db | title+0x3e833b0 |
| ECE1B51627A201A3 | CLEAR_WEATHER_TYPE_PERSIST | void CLEAR_WEATHER_TYPE_PERSIST() | db | title+0x3e83470 |
| A117AF47CF2C2E11 |  | slots `-` -> `-` |  | title+0x3e834b0 |
| 65313A107C5339A2 | GET_CLOSEST_POINT_ON_LINE | Vector3 GET_CLOSEST_POINT_ON_LINE(Vector3 p0, Vector3 p1, Vector3 p2, int p3) | db | title+0x3e834f0 |
| C1E9863F280D9A9B |  | slots `v v v i` -> `f` |  | title+0x3e83570 |
| C4A66B60B1AB2291 |  | slots `v i` -> `q` |  | title+0x3e835f0 |
| FE3B247C095DE5E5 |  | slots `i i i` -> `q` |  | title+0x3e83650 |
| 01905CE10F8F2159 |  | slots `v i` -> `q` |  | title+0x3e836b0 |
| B50C7619AE6B8700 |  | slots `v i` -> `q` |  | title+0x3e83710 |
| 9551F511A302F0F2 | DELETE_INCIDENT | void DELETE_INCIDENT(int p0) | db | title+0x3e83ab0 |
| 36387E8742391C9B | _DOES_ITEM_HAVE_VALID_BASE | bool _DOES_ITEM_HAVE_VALID_BASE(int p0) | db | title+0x3e83c90 |
| E1E167B6AC1CD34E |  | slots `b i` -> `q` |  | title+0x3e83cf0 |
| 28E82D6395957260 |  | slots `b i` -> `q` |  | title+0x3e83d50 |
| 96E960A6566F49B5 |  | slots `v i` -> `q` |  | title+0x3e83db0 |
| 99AD1AF85893C271 |  | slots `i i` -> `q` |  | title+0x3e83e10 |
| B92BEDE7C6CCDCA1 |  | slots `i` -> `q` |  | title+0x3e83e70 |
| 76517B4F83CD27C4 |  | slots `v v v f v q` -> `q` |  | title+0x3e83ed0 |
| C7EEFE169F131B1B |  | slots `i i` -> `-` |  | title+0x3e83f50 |
| 1C1C58030AAA1665 |  | slots `i i i` -> `q` |  | title+0x3e83fa0 |
| 393BEE86D6E94CF2 |  | slots `-` -> `-` | stub | title+0x3e84000 |
| 8D8F3FA93F9BF140 |  | slots `f` -> `-` |  | title+0x3e84040 |
| 2AD2076436266599 |  | slots `f` -> `-` |  | title+0x3e84090 |
| 7CB2C44217AD78A0 |  | slots `i q i` -> `q` |  | title+0x3e840e0 |
| 28C06A9D385C0DAE |  | slots `i q q q i q i` -> `q` |  | title+0x3e84140 |
| A490361132B4E30A |  | slots `i q q i q i` -> `q` |  | title+0x3e841c0 |
| D502D51366AA74F3 |  | slots `v` -> `q` |  | title+0x3e84240 |
| 8BF8F9B5401A8A91 | SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY_NEW | void SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY_NEW(Vector3 p0, Vector3 p1, int p2, bool p3, int p4, Vector3 p5, int p6, float p7, Vector3 p8, int p9, int p10, int p11, Vector3 p12) | db | title+0x3e842a0 |
| F485D0741C588BD1 | SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY | void SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY(Vector3 p0, Vector3 p1, int p2, bool p3, int p4, Vector3 p5, int p6, float p7, int p8, Vector3 p9, Vector3 p10) | db | title+0x3e843b0 |
| 389F90D37989AB34 | SHOOT_SINGLE_BULLET_BETWEEN_COORDS | void SHOOT_SINGLE_BULLET_BETWEEN_COORDS(Vector3 p0, Vector3 p1, int p2, bool p3, int p4, Vector3 p5, int p6, float p7, int p8) | ours | Live 2026-12-08: WORKS once a ped holds the weapon (given with _GIVE_WEAPON_TO_PED_BY_DESCRIPTOR): damage 30 took an NPC from 130 to 109, and a tracer shows. With no such ped about, the weapon is not loaded and nothing happens. |
| 95D5986334365DE0 | FIRE_SINGLE_BULLET | void FIRE_SINGLE_BULLET(Any p0) | db | title+0x3e84560 |
| E8D8030504D180D3 |  | slots `i q v q q i` -> `q` |  | title+0x3e845b0 |
| 445E49C55E96BD9E |  | slots `i q v i` -> `q` |  | title+0x3e84630 |
| 1B2FD25990E7ED74 |  | slots `-` -> `-` | stub | title+0x3e846a0 |
| D7387DCE9FF752DA |  | slots `-` -> `-` | stub | title+0x3e846e0 |
| AEF05F7FC9624A4D | FORCE_LIGHTNING_FLASH | void FORCE_LIGHTNING_FLASH() | db | title+0x3e84720 |
| 2E86A683986BCAC8 | _FORCE_LIGHTNING_FLASH_AT_COORDS | void _FORCE_LIGHTNING_FLASH_AT_COORDS(Vector3 p0) | db | title+0x3e84760 |
| D156EE4F49B5BE78 |  | slots `i i` -> `-` |  | title+0x3e847c0 |
| 79F684442F201E3B | GET_ANGLE_BETWEEN_2D_VECTORS | float GET_ANGLE_BETWEEN_2D_VECTORS(float p0, float p1, float p2, float p3) | db | title+0x3e84b50 |
| AFA09F8BEEEE7FB7 |  | slots `i` -> `q` |  | title+0x3e84bb0 |
| E6F5EF355D60987E |  | slots `q` -> `q` |  | title+0x3e84c20 |
| 43D99B6876AB6B17 |  | slots `v` -> `q` |  | title+0x3e84c70 |
| 6C2973E1EC132C3D |  | slots `i f f f q` -> `q` |  | title+0x3e84cd0 |
| 06453B8AE7AE3E39 |  | slots `i i q` -> `q` |  | title+0x3e84d40 |
| 8456A4A63BF91AF7 |  | slots `i i q` -> `q` |  | title+0x3e84da0 |
| 69AA41189543AF68 |  | slots `q q q i` -> `-` |  | title+0x3e84e00 |
| 97EFAD2028C369F5 | GET_COORDS_OF_PROJECTILE_TYPE_WITHIN_DISTANCE | bool GET_COORDS_OF_PROJECTILE_TYPE_WITHIN_DISTANCE(Entity p0, int p1, float p2, Any p3, int p4, int p5) | db | title+0x3e84e80 |
| 285428D440A82814 |  | slots `i i` -> `q` |  | title+0x3e84f40 |
| 2B1050F111FB3F50 | _GET_ENTITY_FROM_ITEM | Entity _GET_ENTITY_FROM_ITEM(int p0) | db | title+0x3e85480 |
| F58B6C49DED21EFB |  | slots `i q` -> `q` |  | title+0x3e854e0 |
| 21657BA953693A3B |  | slots `v` -> `q` |  | title+0x3e85540 |
| C876053467457493 |  | slots `v` -> `q` |  | title+0x3e855a0 |
| 336FF3B161B9577A |  | slots `q q i i` -> `q` |  | title+0x3e85610 |
| 8A7A172421D89484 |  | slots `b i` -> `q` |  | title+0x3e856a0 |
| 030EFF3E882056A7 | GET_FRAME_COUNT | int GET_FRAME_COUNT() | db | title+0x3e85700 |
| EB31C3C7A18DFDD6 | GET_FRAME_TIME | float GET_FRAME_TIME() | db | title+0x3e85740 |
| 03EA8FCE23FA8479 |  | slots `-` -> `q` | stub | title+0x3e85780 |
| DEFC528DB7C473AB | _GET_GAME_TIMER_NON_SCALED_CLIPPED | int _GET_GAME_TIMER_NON_SCALED_CLIPPED() | db | title+0x3e857d0 |
| 582C0998B0981713 | GET_GAME_TIMER | int GET_GAME_TIMER() | db | title+0x3e85810 |
| E7622B4886266059 |  | slots `q q q` -> `q` |  | title+0x3e85850 |
| 004F7197441A49C1 | _GET_GROUND_Z_AND_MATERIAL_FOR_3D_COORD | bool _GET_GROUND_Z_AND_MATERIAL_FOR_3D_COORD(Vector3 p0, int p1, int p2, Any p3, Vector3 p4) | db | title+0x3e858b0 |
| 9CE61954D5D63565 | GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD | bool GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD(Vector3 p0, Any p1, Any p2) | db | title+0x3e85910 |
| FE58E801D3E689E1 |  | slots `i` -> `q` |  | title+0x3e85960 |
| C5DCDCD7FA57F0DE |  | slots `v` -> `q` |  | title+0x3e859b0 |
| 0E21C2761D0FB0EB |  | slots `i i` -> `i` |  | title+0x3e85a00 |
| 36D40BF6D8EA1B16 |  | slots `q` -> `q` |  | title+0x3e85a60 |
| 06D8E39DC72ADFD0 | GET_HEADING_FROM_VECTOR_2D | float GET_HEADING_FROM_VECTOR_2D(float p0, float p1) | db | title+0x3e85ab0 |
| EE7226110FF2DCC4 |  | slots `q i q` -> `q` |  | title+0x3e85b00 |
| D2FA4DD15D9B71AD |  | slots `q q` -> `q` |  | title+0x3e85b60 |
| 417DA746507A12C5 |  | slots `i q q` -> `q` |  | title+0x3e85bc0 |
| 87206AAC2372D00B | _GET_ITEM_TYPE | Any _GET_ITEM_TYPE(int p0) | db | title+0x3e85f80 |
| 2FAB58182347222A | GET_MODEL_DIMENSIONS | void GET_MODEL_DIMENSIONS(Any p0, Any p1, Any p2) | db | title+0x3e867b0 |
| 09D5557CAEFDE2C9 | _GET_NEXT_WEATHER_TYPE_HASH_NAME | int _GET_NEXT_WEATHER_TYPE_HASH_NAME() | db | title+0x3e86810 |
| B89BD7319094ADD8 |  | slots `q` -> `q` |  | title+0x3e86860 |
| 6CD3654A4EA32D06 |  | slots `q q` -> `q` |  | title+0x3e868c0 |
| 8BAC713CC3A0E4B8 |  | slots `i i` -> `q` |  | title+0x3e86940 |
| B92F90AC7F21B6AD |  | slots `i i` -> `q` |  | title+0x3e869a0 |
| 5B021AE768FCC610 | _GET_NUMBER_OF_BULLETS_IMPACTED_ENTITY | int _GET_NUMBER_OF_BULLETS_IMPACTED_ENTITY(Entity p0, bool p1, bool p2) | db | title+0x3e86a00 |
| 767DF28F7ACBEBBB |  | slots `i i i` -> `q` |  | title+0x3e86a70 |
| AFE31A23E7FECC6D | _GET_OBJECT_FROM_INDEXED_ITEM | Object _GET_OBJECT_FROM_INDEXED_ITEM(int p0) | db | title+0x3e86ad0 |
| A1A61CD4B04C12D2 |  | slots `i` -> `q` |  | title+0x3e86b30 |
| EC3033DE5262205E |  | slots `i` -> `q` |  | title+0x3e86b90 |
| 720E1FEEB8C2F549 |  | slots `-` -> `q` |  | title+0x3e86be0 |
| BF98232BC004EAAC | _GET_PED_FROM_INDEXED_ITEM | Ped _GET_PED_FROM_INDEXED_ITEM(int p0) | db | title+0x3e86c30 |
| BD9503EBA72EEA97 |  | slots `i` -> `v` |  | title+0x3e86c90 |
| DDDB538E4C474272 |  | slots `-` -> `q` |  | title+0x3e86cf0 |
| 7F8ADB0301DBABC2 |  | slots `i i q` -> `q` |  | title+0x3e86d40 |
| D3772573BB676DDD |  | slots `i` -> `f` |  | title+0x3e86da0 |
| B6A912351184D06A |  | slots `i q q q` -> `q` |  | title+0x3e86e00 |
| D542F43AAF6245E2 |  | slots `i i q` -> `q` |  | title+0x3e86e60 |
| 4358CD16B414BD51 | _GET_PREV_WEATHER_TYPE_HASH_NAME | int _GET_PREV_WEATHER_TYPE_HASH_NAME() | db | title+0x3e86ec0 |
| 9EFA59526A876795 |  | slots `q q i f q q i i` -> `q` |  | title+0x3e86f10 |
| CFAA3941C99C273E |  | slots `q` -> `q` |  | title+0x3e86fe0 |
| 3ECFDDB46CE4A0B3 | GET_RAIN_LEVEL | float GET_RAIN_LEVEL() | db | title+0x3e87050 |
| DBF781FADEF18E60 |  | slots `-` -> `f` |  | title+0x3e870b0 |
| 549A950E5103428F |  | slots `f` -> `f` |  | title+0x3e87110 |
| 7F4740FDD1FC90FB | GET_REAL_WORLD_TIME | Any GET_REAL_WORLD_TIME() | db | title+0x3e87170 |
| 13862361F7FDA81F |  | slots `q q i i ? i i` -> `q` |  | title+0x3e871c0 |
| B436A07F7A99227E |  | slots `q q i i ? i i` -> `q` |  | title+0x3e87270 |
| 030E16E5AB6D70F9 |  | slots `q q i i ? i i` -> `q` |  | title+0x3e87320 |
| 6D33F1CC8C1FB6A6 |  | slots `q q i i i ? i i` -> `q` |  | title+0x3e873d0 |
| 10C356DB91BC37FE |  | slots `q q i i i ? i i` -> `q` |  | title+0x3e87490 |
| C89881405AB31556 |  | slots `q q i i i ? i i` -> `f` |  | title+0x3e87550 |
| B5861D31A27F7772 |  | slots `i i i i q` -> `q` |  | title+0x3e87610 |
| B64F9880642AC1D1 |  | slots `i q i` -> `q` |  | title+0x3e87680 |
| 3A7999839CDE6897 | GET_SCRIPT_TIME_WITHIN_FRAME_IN_MICROSECONDS | float GET_SCRIPT_TIME_WITHIN_FRAME_IN_MICROSECONDS() | db | title+0x3e87a70 |
| 5B18E7A46F12F62E |  | slots `i` -> `q` |  | title+0x3e87ab0 |
| 0ACC0AA2A49B0ABF |  | slots `i i` -> `q` |  | title+0x3e87b00 |
| D8FB6FBC27A4DA76 |  | slots `i i` -> `q` |  | title+0x3e87b60 |
| BE41E8F6E1A28D8F | GET_SNOW_LEVEL | float GET_SNOW_LEVEL() | db | title+0x3e87bd0 |
| 7E79460914D3E425 |  | slots `q` -> `q` |  | title+0x3e87c30 |
| 51BF6DDF6E7237B1 |  | slots `i` -> `q` |  | title+0x3e87ca0 |
| 086AC7EAE4F9A5D4 | _GET_STATUS_OF_SAVEGAME_OPERATION | int _GET_STATUS_OF_SAVEGAME_OPERATION(int p0) | db | title+0x3e87d00 |
| ABA6395F01117A29 |  | slots `i i` -> `q` |  | title+0x3e87d60 |
| 51C501E3C0CE8D01 | GET_SYSTEM_TIME_STEP | float GET_SYSTEM_TIME_STEP() | db | title+0x3e87dd0 |
| E81CA5834180DDAB | GET_SYSTEM_TIME | int GET_SYSTEM_TIME() | db | title+0x3e87e10 |
| 0BB20F74B5A25613 |  | slots `-` -> `q` |  | title+0x3e87e50 |
| D12B57E626BBC4B2 |  | slots `q q` -> `q` |  | title+0x3e87ea0 |
| E8C8E64C1A873751 | _GET_VEHICLE_FROM_INDEXED_ITEM | Vehicle _GET_VEHICLE_FROM_INDEXED_ITEM(int p0) | db | title+0x3e88100 |
| C6083B9EAAA46238 |  | slots `q q i i` -> `q` |  | title+0x3e88160 |
| 0D1C6CB33404B6AE |  | slots `i q i` -> `q` |  | title+0x3e881f0 |
| A738577037841648 |  | slots `i` -> `f` |  | title+0x3e88250 |
| CBFBC5628262AF10 |  | slots `i i i i` -> `f` |  | title+0x3e882b0 |
| CB05E36A4C6A877F |  | slots `i` -> `f` |  | title+0x3e88330 |
| 920A74A242761CEA |  | slots `i i i i` -> `f` |  | title+0x3e88390 |
| B26AD661DC03CFB8 |  | slots `i i` -> `q` |  | title+0x3e88410 |
| 0AD17D3FEACC4526 |  | slots `i i` -> `v` |  | title+0x3e88470 |
| 7889750644D82A6E |  | slots `i i` -> `q` |  | title+0x3e884e0 |
| 0A2C87B322A9F541 | _GET_FORCED_WEATHER | void _GET_FORCED_WEATHER(Any p0, Any p1) | db | title+0x3e88890 |
| 3F3ACBCC0677FAF4 |  | slots `-` -> `q` |  | title+0x3e888e0 |
| A8DEA12430B4DBDA |  | slots `-` -> `q` |  | title+0x3e88930 |
| 538F38AD956F1774 |  | slots `-` -> `q` |  | title+0x3e88980 |
| CBD0EB0DF539864D | GET_CURR_WEATHER_STATE | void GET_CURR_WEATHER_STATE(Any p0, Any p1, Any p2) | db | title+0x3e889d0 |
| 5071F60BB354A77E |  | slots `i i` -> `f` |  | title+0x3e88a30 |
| 1DB7C07A600EA75A |  | slots `f q q q v i` -> `-` |  | title+0x3e88aa0 |
| FBEEAF5B004818B1 | GET_WIND_SPEED | float GET_WIND_SPEED() | db | title+0x3e88b10 |
| C10B2518DEDEC47C |  | slots `v q` -> `-` |  | title+0x3e88b70 |
| B26F723EC6E0F618 |  | slots `i` -> `q` |  | title+0x3e88bd0 |
| 6B56EBD5447CE98C |  | slots `i` -> `q` |  | title+0x3e88c40 |
| 2241C9B6F0DCF21F |  | slots `q q i i` -> `q` |  | title+0x3e88cb0 |
| 30BEE7EB3EAC1A43 | HAS_BULLET_IMPACTED_IN_AREA | bool HAS_BULLET_IMPACTED_IN_AREA(Vector3 p0, float p1, bool p2, bool p3) | db | title+0x3e88dd0 |
| 7A04DDFF3F92707F |  | slots `i i i` -> `q` |  | title+0x3e88e50 |
| 67F550CEA2069617 |  | slots `q q` -> `q` |  | title+0x3e88ec0 |
| F0A0B942B6F71A39 |  | slots `q q i` -> `q` |  | title+0x3e88f40 |
| A63AF79C781BB541 |  | slots `i i` -> `q` |  | title+0x3e88fc0 |
| FCB8DFE9665755DB |  | slots `q i` -> `q` |  | title+0x3e89020 |
| 2C0DA863D96CBF7C |  | slots `q q` -> `q` |  | title+0x3e89090 |
| FDF92E7C584EED5A |  | slots `-` -> `q` |  | title+0x3e89110 |
| 84CF02E7B3799D9D |  | slots `-` -> `q` |  | title+0x3e89160 |
| 18CF65CAE4C1D544 |  | slots `i f f q v` -> `-` |  | title+0x3e891b0 |
| E349AAF564B186C4 |  | slots `-` -> `-` |  | title+0x3e89230 |
| 89A26B655BE4EE2C |  | slots `i q` -> `q` |  | title+0x3e89270 |
| 35495A6A573B5D01 |  | slots `v` -> `q` |  | title+0x3e89330 |
| 3BA6786D32DAC86E |  | slots `v` -> `q` |  | title+0x3e89390 |
| F1FDDA92A0A0FE0D |  | slots `i q q q q q q` -> `q` |  | title+0x3e893f0 |
| 0F6ED769F4BE5742 |  | slots `i` -> `q` |  | title+0x3e896a0 |
| 97EF00AE2929FDB1 |  | slots `i i` -> `q` |  | title+0x3e89700 |
| 805257DB900F3DE4 |  | slots `i q` -> `q` |  | title+0x3e89760 |
| FE42D314AE5BFD32 |  | slots `i q` -> `q` |  | title+0x3e89820 |
| C9EDCC5CD8AED9FD |  | slots `i q` -> `q` |  | title+0x3e898e0 |
| 33A0BCDC3D828DE9 |  | slots `i q` -> `q` |  | title+0x3e899a0 |
| 3478D513180FEE2F |  | slots `i q` -> `q` |  | title+0x3e89a60 |
| D164F9540BA81328 |  | slots `i q` -> `q` |  | title+0x3e89b20 |
| 01E80CB455F4D57A |  | slots `i q` -> `q` |  | title+0x3e89be0 |
| 63DA4F4BDF9233AA |  | slots `i i i` -> `q` |  | title+0x3e89ca0 |
| 788D286139AD02CF | IS_BULLET_IN_AREA | bool IS_BULLET_IN_AREA(Vector3 p0, float p1, bool p2) | db | title+0x3e8bb80 |
| 765C023CFD68C8C9 |  | slots `i i` -> `q` |  | title+0x3e8bbf0 |
| 53E6F24E5FE3AEE7 |  | slots `i` -> `q` |  | title+0x3e8bc50 |
| 128B4AF1E366DE4D |  | slots `-` -> `q` | stub | title+0x3e8bcb0 |
| 2BEDDB95C60D4E45 | IS_INCIDENT_VALID | bool IS_INCIDENT_VALID(int p0, bool p1) | db | title+0x3e8bd90 |
| BC7CEFEA7DA35C12 | IS_POSITION_OCCUPIED | bool IS_POSITION_OCCUPIED(Vector3 p0, float p1, bool p2, bool p3, int p4, bool p5, int p6, Vector3 p7, int p8) | db | title+0x3e8c290 |
| 020376BEFA4FF9E1 | IS_PROJECTILE_IN_AREA | bool IS_PROJECTILE_IN_AREA(Vector3 p0, Entity p1, bool p2) | db | title+0x3e8c350 |
| 2CCF466CEB1A1080 |  | slots `i i` -> `q` |  | title+0x3e8c3d0 |
| 1EBDCA38FB69A046 | IS_PROJECTILE_TYPE_IN_AREA | bool IS_PROJECTILE_TYPE_IN_AREA(Vector3 p0, Entity p1, int p2, bool p3) | db | title+0x3e8c430 |
| 7753CBBD1F06EB8C |  | slots `i i i` -> `q` |  | title+0x3e8c4b0 |
| 26129B3B0AE36455 | IS_PROJECTILE_TYPE_WITHIN_DISTANCE | bool IS_PROJECTILE_TYPE_WITHIN_DISTANCE(Vector3 p0, int p1, float p2, bool p3) | db | title+0x3e8c510 |
| DF426314DCD4B02A |  | slots `-` -> `q` |  | title+0x3e8c5b0 |
| D9CB15D99D119658 |  | slots `i` -> `q` |  | title+0x3e8c600 |
| 25B9A814D864F969 | _QUEUE_SAVEGAME_OPERATION | bool _QUEUE_SAVEGAME_OPERATION(int p0) | db | title+0x3e8eb30 |
| 96ECCB0515355B5A |  | slots `-` -> `-` |  | title+0x3e8eb90 |
| 01668BE528FB3042 |  | slots `q` -> `-` |  | title+0x3e8ebd0 |
| B31A695CA55825E5 |  | slots `q` -> `-` |  | title+0x3e8ec80 |
| 0FE70805F79483CA |  | slots `i i i` -> `q` |  | title+0x3e8ed30 |
| 7F60561B4C0BEB25 |  | slots `i q i i` -> `q` |  | title+0x3e8ed90 |
| 3CFD57A79D6877CE |  | slots `i` -> `-` |  | title+0x3e8ee00 |
| 8D7FC24751107432 |  | slots `i` -> `-` |  | title+0x3e8ee50 |
| 73D9CF64D8561193 |  | slots `q i` -> `-` |  | title+0x3e8eea0 |
| 3D5E3D9C92683648 |  | slots `v` -> `-` |  | title+0x3e8ef00 |
| 24B7F84B4D189D25 |  | slots `i q` -> `-` |  | title+0x3e8ef60 |
| 797223A4B608AE09 | REMOVE_DISPATCH_SPAWN_BLOCKING_AREA | void REMOVE_DISPATCH_SPAWN_BLOCKING_AREA(int p0) | db | title+0x3e8efb0 |
| D74E21B50513F772 | SET_GAME_PAUSED | void SET_GAME_PAUSED(bool p0) | db | title+0x3e906e0 |
| DDB8A43E03C55389 |  | slots `i` -> `-` |  | title+0x3e90730 |
| BCDD1890C94DD6E5 |  | slots `i i i` -> `q` |  | title+0x3e90780 |
| 469B4D7149A5CD26 |  | slots `i` -> `-` |  | title+0x3e907e0 |
| 37C62CA51CFFFBFF |  | slots `i i` -> `-` |  | title+0x3e90830 |
| F851225DB2846A9D |  | slots `i v` -> `-` |  | title+0x3e90880 |
| DB556AD884F1EAA1 |  | slots `i` -> `-` |  | title+0x3e908e0 |
| 17F3890A33BB0E1C |  | slots `i` -> `-` |  | title+0x3e90930 |
| 9B10D2F10DC7C11E |  | slots `i v q` -> `-` |  | title+0x3e90980 |
| D97CF029E6C203FA | SET_RAIN | void SET_RAIN(float p0) | db | title+0x3e913f0 |
| 1354C38D91A58041 | SET_RANDOM_WEATHER_TYPE | void SET_RANDOM_WEATHER_TYPE(bool p0, Any p1) | db | title+0x3e91440 |
| 1911CB718B03970E |  | slots `i` -> `-` |  | title+0x3e91490 |
| 0A448C7BE12A8065 |  | slots `q` -> `-` |  | title+0x3e914e0 |
| 5DEA1F1A979DE4FB |  | slots `i i i` -> `-` |  | title+0x3e91590 |
| F33E27C8D1F03DC0 |  | slots `i i i` -> `-` |  | title+0x3e915e0 |
| B95D6C052D41C9D1 |  | slots `f` -> `-` |  | title+0x3e91630 |
| E9A47BB4FEA07BFB |  | slots `f` -> `-` |  | title+0x3e91680 |
| 670513015E5CCC78 |  | slots `f` -> `-` |  | title+0x3e916d0 |
| AF7AB7A9697D509F | SET_TIME_SCALE | void SET_TIME_SCALE(float p0) | db | title+0x3e91720 |
| AD8AF72A3A7F5A90 |  | slots `i` -> `-` |  | title+0x3e91770 |
| 83959D5574D7F0BE |  | slots `i i` -> `-` |  | title+0x3e917c0 |
| D68498E65D4DEE16 |  | slots `i` -> `-` |  | title+0x3e91810 |
| 247EEB5028B53208 | _SET_WEATHER_TYPE_FROZEN | void _SET_WEATHER_TYPE_FROZEN(bool p0) | db | title+0x3e91fc0 |
| 5E2192A205C1C357 | SET_CURR_WEATHER_STATE | void SET_CURR_WEATHER_STATE(int p0, int p1, float p2, bool p3) | db | title+0x3e92010 |
| B271E5BC174BBA1F |  | slots `i f f` -> `-` |  | title+0x3e92070 |
| 01F6A4A5A6E8B0E5 | SET_WEATHER_TYPE | void SET_WEATHER_TYPE(uint32_t weather, bool p1, bool p2, bool p3, float transition, bool p5, bool p6) | ours | title+0x3E920D0. joaat('rain') = 0x54A69840 (with true,true,true,0.0,false,false and _SET_WEATHER_TYPE_FROZEN(true)) gave rain at once; the game then reports 0x2F55E2BE from _GET_NEXT/_PREV_WEATHER_TYPE_HASH_NAME. Free roam started on 0x93874CE2 -> 0x2ADBAD80 (names unknown; not FiveM's). |
| A0A82DD5D52BBF6E |  | slots `f` -> `-` |  | title+0x3e92150 |
| 23FB56602FF3D27D | SET_WIND_SPEED | void SET_WIND_SPEED(float p0) | db | title+0x3e921a0 |
| 16D61BD21189FA24 |  | slots `i i` -> `-` |  | title+0x3e921f0 |
| 1739EA0648CE27FD |  | slots `i i` -> `-` |  | title+0x3e92240 |
| FCB571B66B36854D |  | slots `-` -> `q` |  | title+0x3e92290 |
| 6F76FDF36D014BBC |  | slots `q q v i i` -> `q` |  | title+0x3e922e0 |
| CBA0BB22FE8830DF | _SHOULD_USE_24_HOUR_CLOCK | bool _SHOULD_USE_24_HOUR_CLOCK() | db | title+0x3e92380 |
| 45ADEEF5A743238A | _SHOULD_USE_METRIC_MEASUREMENTS_2 | bool _SHOULD_USE_METRIC_MEASUREMENTS_2() | db | title+0x3e923d0 |
| 8A4554B000B550CD | _SHOULD_USE_METRIC_TEMPERATURE | bool _SHOULD_USE_METRIC_TEMPERATURE() | db | title+0x3e92420 |
| 1247A15D70DBEA80 | _SHOULD_USE_METRIC_WEIGHT | bool _SHOULD_USE_METRIC_WEIGHT() | db | title+0x3e92470 |
| BD005E57FD17BD69 |  | slots `-` -> `-` |  | title+0x3e924c0 |
| AF10CDDE830690ED |  | slots `i` -> `q` |  | title+0x3e92500 |
| 55BA386B4D608246 |  | slots `-` -> `i` |  | title+0x3e92560 |
| 61AFCD525911DC6C |  | slots `i i q i` -> `q` |  | title+0x3e925b0 |
| 6E17E8E6D54EB2D2 |  | slots `q` -> `-` |  | title+0x3e92610 |
| 25FB18B92A6F2FE1 |  | slots `i` -> `-` |  | title+0x3e92660 |
| 7A229EFFC2F1539C | NETWORK_SET_SCRIPT_IS_SAFE_FOR_NETWORK_GAME | void NETWORK_SET_SCRIPT_IS_SAFE_FOR_NETWORK_GAME() | db | title+0x3e92930 |
| B21EAEECFFE1B337 |  | slots `i i` -> `-` |  | title+0x3e92970 |
| 3F78690E9BF05522 |  | slots `q i` -> `q` |  | title+0x3e929c0 |
| E7A071149A73631C |  | slots `i q` -> `q` |  | title+0x3e92a20 |
| A438C806B972B667 |  | slots `i q` -> `q` |  | title+0x3e92a80 |
| 69BA2F8A74D8585D |  | slots `q q` -> `q` |  | title+0x3e92ae0 |
| B1C514F4193141C0 |  | slots `i q` -> `q` |  | title+0x3e92b40 |
| B4050785364D865A |  | slots `i q` -> `v` |  | title+0x3e92ba0 |
| 5EFC49F088F38578 |  | slots `i q` -> `q` |  | title+0x3e92c10 |
| E303B820846F6E53 |  | slots `i q` -> `q` |  | title+0x3e92c70 |
| 3D6802361C5BBB26 |  | slots `i q` -> `q` |  | title+0x3e92cd0 |
| 0CF51CD7FE7BFD8A |  | slots `i q` -> `q` |  | title+0x3e92d30 |
| 8B0CFD21E25B51C4 |  | slots `q q ? i i v i` -> `q` |  | title+0x3e92d90 |
| 8FA3EB75D0CF4B5B |  | slots `q q q` -> `q` |  | title+0x3e92e10 |
| 05A39E4AC2EB3F37 |  | slots `i i` -> `q` |  | title+0x3e92e70 |
| 34F5EF7DD059B814 |  | slots `i` -> `q` |  | title+0x3e92ed0 |
| 5DE8427DFFAFF878 |  | slots `-` -> `-` |  | title+0x3e92f30 |
| 282F8C103DA27291 |  | slots `i` -> `-` |  | title+0x3e92f70 |
