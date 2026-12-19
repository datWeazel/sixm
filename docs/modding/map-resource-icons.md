# Resource map icons

Declare the PNG in the resource's `files` list. Register it once in the
client script, then pass the returned handle to `map.marks`.

```luau
local sprite = map.icon and map.icon("meet", "icons/meet.png")
map.marks({{
    x = 10, y = 20, z = 30, kind = "place", label = "Meet",
    icon = sprite or "blip_race"
}})
```

Custom PNGs require a host that supports deferred DLL unloading. On an older
host, `map.icon` returns nil and the mark uses its built-in sprite.

Only files in the calling resource are accepted. PNGs are limited to
300 KiB and 256 pixels per side, checked from the file's header before
anything is decoded. Each resource can register up to eight icons; the
client has 10 spare slots in total, and a slot is taken when `map.icon` is
called, so a call that will be refused does no work. The picture is made once
on a background worker, not in the script's call, and is put on the map a
moment later. Reusing a name with different PNG bytes requires removing it
first with `map.icon(name, nil)`.

What `map.icon` returns is a handle for this registration of this resource,
not a sprite another resource could reuse. Once the icon is removed or the
resource stops, marks that still use its handle show the mark kind's
built-in sprite, also after another icon is given the same slot, and a mark
of another resource that uses the handle does the same. A slot is given out
again only when the game's own picture is confirmed back (or the game's
dictionary is confirmed to have been loaded again); if the game does not
take it back at once, the slot stays reserved and is tried again.

When FasterMP unloads, queued conversions are cancelled. The host keeps the
DLL loaded while an active conversion finishes and while game pictures still
need restoring. A deferred reload resumes when unloading is safe.

If registration fails, use the built-in sprite in the example. Until the
picture is on the map, and while the game's dictionary is unavailable,
`map.marks` also uses the mark kind's built-in sprite. A PNG whose data is
not valid (its header can be) is dropped by the worker and its marks use the
built-in sprite. The game draws the PNG's alpha shape with the blip style's
colour. The script must share the resource and mark data with each client
that should see it.

Handles are opaque, local to one client and owned by the registering resource.
Keep and pass the returned string unchanged. Send the icon name and pin data
to other clients, which register their own copy. Native sprite names and hashes
remain supported. Removed handles never become native sprite hashes.

On the FasterMP host bridge, unloading waits if the game still holds a
custom texture. A later unload attempt retries the restore. The stopped
mod stays loaded until the receipt can be released. Other loaders must
support the optional `larp_mod_can_unload` export to provide this protection.
