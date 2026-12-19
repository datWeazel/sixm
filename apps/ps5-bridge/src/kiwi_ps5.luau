-- PS5 bridge: the car screens KiwiRP's text menus leave to its web page. They ask its server for the same things as the
-- page does, and the server decides. Put among its own screens by kiwi.rs, whose helpers these use.
VALIDER, REVENIR = "Croix", "Rond"
do
	local vendus
	local function catalogue()
		if vendus then return vendus end
		local ok, s = pcall(function() return files.read("ui/catalogue.js") end)
		local l = {}
		for x in (if ok and type(s) == "string" then s else ""):gmatch("%b{}") do
			local m, n, c, p = x:match('"m":"(%x+)"'), x:match('"n":"([^"]*)"'), x:match('"c":"([^"]*)"'), tonumber(x:match('"p":(%d+)'))
			if m and n and c and p and not x:find('"x":', 1, true) then l[#l + 1] = { m = m, n = n, c = c, p = p, l = x:match('"l":"([^"]*)"') } end
		end
		if #l > 0 then vendus = l end
		return l
	end
	local RETOUR = { t = "Retour", f = retour }
	function E.concession(d, fin)
		local l, vus = {}, {}
		if not d.c then
			for _, x in catalogue() do
				if not vus[x.c] then vus[x.c] = true l[#l + 1] = { t = x.c, f = function() aller("concession", { c = x.c }) end } end
			end
			if #l == 0 then return fin("Concession", "L'interface n'a pas pu s'ouvrir. Réessaie.", { RETOUR }) end
			l[#l + 1] = { t = "Mon garage", f = function() aller("garage") end }
			return fin("Concession", "En banque : " .. euro(S.banque), l)
		end
		local t = {}
		for _, x in catalogue() do if x.c == d.c then t[#t + 1] = x end end
		table.sort(t, function(a, b) return if a.p == b.p then a.n < b.n else a.p < b.p end)
		for _, x in t do
			l[#l + 1] = { t = B(x.n), v = B(euro(x.p)), ton2 = if x.p > (tonumber(S.banque) or 0) then "dim" else "good",
				aide = if x.l == "marina" then "Sort d'une marina" elseif x.l then "Sort d'un aérodrome" else nil,
				f = function()
					if x.p > (tonumber(S.banque) or 0) then return avertir("Pas assez d'argent") end
					confirmer("Acheter", B(x.n .. DP() .. euro(x.p)), function()
						faire("acheter_vehicule", { modele = x.m }, function(r)
							if type(r) == "table" and r.nom then avertir(tostring(r.nom) .. " est à toi", "Plaque " .. tostring(r.plaque) .. ". Il t'attend au garage.") end
							rendre()
						end)
					end, "Acheter")
				end }
		end
		fin(d.c, "En banque : " .. euro(S.banque), l)
	end
	local function cible() return { obj = S.vehicule.obj, plaque = S.vehicule.plaque, modele = S.vehicule.modele } end
	local function essence() return math.floor(tonumber(S.essence) or tonumber(S.vehicule.essence) or 0) end
	local function dit() return { B(propre(S.vehicule.nom) .. "   " .. propre(S.vehicule.plaque)), essence() .. " % de carburant" } end
	local function plein(station)
		local q = cible()
		q.station, q.maximum = station, math.max(1, math.ceil((tonumber(C.prix_plein) or 0) * (1 - essence() / 100) * (if station then 1 else 1.5)))
		return { t = if station then "Faire le plein" else "Plein livré", v = B("max " .. euro(q.maximum)), f = if essence() < 100 then function()
			faire("plein", q, function(r)
				avertir("Plein fait", if type(r) == "table" and r.prix then B(euro(r.prix)) else nil)
				if station then fermer() else rendre() end
			end)
		end else nil }
	end
	function E.station(_, fin)
		if type(S.vehicule) ~= "table" then return fin("Station-service", "Sors un véhicule du garage pour faire le plein.", { RETOUR }) end
		fin("Station-service", dit(), { plein(true), RETOUR })
	end
	function E.vehicule(_, fin)
		local l, sien, m = {}, type(S.vehicule) == "table", C.metiers[S.metier]
		if sien then
			l[1] = plein(false)
			l[2] = { t = "Ranger", f = function() faire("ranger", cible(), rendre) end }
		end
		local function ordre(t, quoi) l[#l + 1] = { t = t, f = function() poster("vehicule_commande", { quoi = quoi }, function(r) if not r.ok then avertir(tostring(r.v)) end end) end } end
		if sien or tour.voiture then ordre("Les portes", "portes") ordre("Le capot", "capot") ordre("Le coffre", "coffre") end
		if tour.voiture then ordre("Couper le moteur", "couper") ordre("Démarrer le moteur", "demarrer") end
		for i, v in m and m.vehicules or {} do
			l[#l + 1] = { t = if type(v) == "table" then v[1] else v, v = "Sortir", f = function() faire("vehicule_service", { numero = i }, fermer) end }
		end
		for _, k in { { "kit_reparation", "Réparer avec un kit" }, { "jerrican", "Verser le jerrican" } } do
			if S.sac and S.sac[k[1]] then l[#l + 1] = { t = k[2], f = function() faire("utiliser", { objet = k[1] }, fermer) end } end
		end
		l[#l + 1] = { t = "Ouvrir le garage", f = function() aller("garage") end }
		fin("Véhicule", if sien then dit() else nil, l)
	end
end
-- In a rolling car, D-pad right opens their Vehicle menu. They ask FiveM's functions whether it rolls, which a script that is
-- no FiveM resource does not have: the three they need for that, and no others, from where we are.
if PlayerPedId == nil and GetVehiclePedIsIn == nil and GetEntitySpeed == nil then
	local avant, quand, allure = nil, 0, 0
	set_interval(200, function()
		local m = me()
		local p = m and player(m.id)
		local pos, t = p and p.pos, now()
		if pos and avant and t > quand then
			local d = math.sqrt((pos.x - avant.x) ^ 2 + (pos.y - avant.y) ^ 2)
			allure = if d < 40 then d / (t - quand) else 0
		end
		avant, quand = pos and { x = pos.x, y = pos.y }, t
	end)
	function PlayerPedId() return 1 end
	function GetVehiclePedIsIn() return if car.health() then 2 else 0 end
	function GetEntitySpeed() return allure end
end
