'use strict';
/**
 * Exports the data for one Showdown format's legal pool from the pinned Showdown into JSON.
 *
 *   node tools/datagen/export.js [formatid]      (default the regulation's, tools/regulation.js)
 *
 * Writes data/<formatid>.json (what the engine needs to run battles) and
 * data/<formatid>.learnsets.json (legal moves per species, for generating random teams).
 *
 *   node tools/datagen/export.js --mod <mod|all>
 *
 * Writes a mod's whole dex for engine-all instead: data/all/<mod>.json and its learnsets
 * (`all`: every mod in MODS; `all` and `champions` also write engine-all's copy of the Reg M-C
 * pool, data/all/gen9championsvgc2026regmc.json and its learnsets).
 *
 * Two Showdown pins (scripts/setup-showdown.sh): a format's pool comes from sleek's
 * (vendor/pokemon-showdown), everything under data/all/ from engine-all's (vendor/showdown-all).
 * Output is canonical: keys sorted, entries sorted by id, so regenerating from the same
 * Showdown commit gives byte-identical files.
 */

const fs = require('fs');
const path = require('path');
const {execSync} = require('child_process');

const ROOT = path.join(__dirname, '..', '..');

const {showdownRoot} = require('../showdown-root');

/** A pin's built Showdown (`sleek` or `all`): its checkout and its sim's exports, loaded once. */
const loaded = {};
function showdown(pin) {
	if (!loaded[pin]) {
		const root = showdownRoot(pin);
		loaded[pin] = {root, ...require(path.join(root, 'dist', 'sim'))};
	}
	return loaded[pin];
}

/** Fields that describe presentation or other formats, never battle behaviour. */
const NOISE = new Set([
	'fullname', 'effectType', 'exists', 'gen', 'isNonstandard', 'noCopy', 'affectsFainted', 'sourceEffect',
	'desc', 'shortDesc', 'contestType', 'maxMove', 'zMove', 'isZ', 'isMax', 'spriteid', 'spritenum',
	'tier', 'doublesTier', 'natDexTier', 'evos', 'prevo', 'nfe', 'eggGroups', 'canHatch', 'color', 'heightm',
	'tags', 'unreleasedHidden', 'maleOnlyHidden', 'gmaxUnreleased', 'cannotDynamax', 'canGigantamax',
	'rating', 'num', 'bst', 'weighthg', 'isPokeball', 'zMoveFrom', 'zMoveType', 'zMoveUser', 'itemUser',
]);

/** Names of the effect handlers (onHit, onModifyDamage, ...) defined on an object. */
function handlers(object) {
	if (!object || typeof object !== 'object') return [];
	return Object.keys(object).filter(key => typeof object[key] === 'function').sort();
}

/** A plain, JSON-safe copy without functions or noise fields, with sorted keys. */
function plain(value, depth = 0) {
	if (Array.isArray(value)) return value.map(v => plain(v, depth + 1));
	if (value && typeof value === 'object') {
		const out = {};
		for (const key of Object.keys(value).sort()) {
			const v = value[key];
			if (typeof v === 'function' || v === undefined) continue;
			if (depth === 0 && NOISE.has(key)) continue;
			out[key] = plain(v, depth + 1);
		}
		return out;
	}
	return value;
}

/** Handlers hidden inside a move's secondary effects and self effect, such as Tri Attack's `secondary.onHit`. */
function nestedHandlers(object) {
	const found = [];
	(object.secondaries || []).forEach((secondary, i) => {
		for (const name of handlers(secondary)) found.push(`secondaries.${i}.${name}`);
		for (const name of handlers(secondary.self)) found.push(`secondaries.${i}.self.${name}`);
	});
	for (const name of handlers(object.self)) found.push(`self.${name}`);
	return found.sort();
}

/** The data for an effect (move, ability, item), plus which handlers make it scripted. */
function effect(object) {
	const own = handlers(object);
	const condition = handlers(object.condition);
	const nested = nestedHandlers(object);
	return {
		...plain(object),
		handlers: own,
		condition_handlers: condition,
		nested_handlers: nested,
		scripted: own.length > 0 || condition.length > 0 || nested.length > 0,
	};
}

function legalPool(formatid, pin = 'sleek') {
	const {Dex, TeamValidator} = showdown(pin);
	const format = Dex.formats.get(formatid);
	if (!format.exists) throw new Error(`unknown format ${formatid}`);
	const dex = Dex.forFormat(format);
	const ruleTable = Dex.formats.getRuleTable(format);
	const validator = TeamValidator.get(format);

	const isLegal = s => s.exists && !s.isNonstandard && s.tier !== 'Illegal' && !ruleTable.isBannedSpecies(s);
	const legal = dex.species.all().filter(s => isLegal(s) && !s.battleOnly);
	// Battle-only formes (Megas) reachable from a legal species.
	const battleOnly = dex.species.all().filter(s => isLegal(s) && s.battleOnly);

	const learnsets = {};
	const moveIds = new Set();
	for (const species of legal) {
		const moves = [...dex.species.getMovePool(species.id)]
			.map(id => dex.moves.get(id))
			.filter(m => m.exists && !m.isNonstandard)
			.map(m => m.id)
			.sort();
		learnsets[species.id] = moves;
		moves.forEach(id => moveIds.add(id));
	}
	const abilityIds = new Set();
	for (const s of [...legal, ...battleOnly]) {
		for (const name of Object.values(s.abilities)) {
			const a = dex.abilities.get(name);
			if (a.exists && !a.isNonstandard) abilityIds.add(a.id);
		}
	}
	const items = dex.items.all().filter(i => !i.isNonstandard);

	// Sanity check: every exported species passes Showdown's own validator with a trivial set.
	for (const s of legal) {
		const problems = validator.validateSet({
			species: s.name, name: s.name, ability: Object.values(s.abilities)[0], item: '',
			moves: [learnsets[s.id][0]], nature: 'Hardy', level: 50,
			evs: {hp: 0, atk: 0, def: 0, spa: 0, spd: 0, spe: 0},
			ivs: {hp: 31, atk: 31, def: 31, spa: 31, spd: 31, spe: 31},
		}, {});
		if (problems && problems.length) throw new Error(`${s.name} failed validation: ${problems[0]}`);
	}

	const byId = (a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
	const types = dex.types.names().filter(t => t !== 'Stellar');
	// Z-Moves' data, in the mods of gen 7 on (the gens with Z-Moves): a move's Z-Move power (the
	// Move constructor's table by base power when the data gives none), or its Z effect.
	const zMoves = dex.gen >= 7;
	return {
		dex,
		format,
		species: [...legal.map(s => ({...plain(s), legal: true})), ...battleOnly.map(s => ({...plain(s), legal: false}))].sort(byId),
		moves: [...moveIds].map(id => effect(dex.moves.get(id))).sort(byId),
		abilities: [...abilityIds].map(id => effect(dex.abilities.get(id))).sort(byId),
		items: items.map(effect).sort(byId),
		// Struggle is never in a learnset but every Pokémon falls back to it with no PP left.
		struggle: effect(dex.moves.get('struggle')),
		natures: dex.natures.all().map(n => ({id: n.id, name: n.name, plus: n.plus || null, minus: n.minus || null})).sort(byId),
		// damage_taken[defending][attacking]: 0 neutral, 1 weak, 2 resists, 3 immune (Showdown's codes).
		types,
		damage_taken: Object.fromEntries(types.map(t => [t, Object.fromEntries(types.map(a => [a, dex.types.get(t).damageTaken[a]]))])),
		// Non-type immunities by defending type (powder, par, brn, psn, tox, frz, weather, ...).
		effect_immunities: Object.fromEntries(types.map(t => {
			const taken = dex.types.get(t).damageTaken;
			return [t, Object.keys(taken).filter(k => !dex.types.isName(k) && taken[k] === 3).sort()];
		})),
		learnsets,
	};
}

function canonical(value) {
	return JSON.stringify(plain(value, 1), null, '\t') + '\n';
}

function showdownCommit(pin) {
	// Git hooks run with GIT_DIR and GIT_INDEX_FILE set, which would point at this repository
	// instead of the Showdown checkout (in a worktree, `git commit` hooks do).
	const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('GIT_')));
	return execSync('git rev-parse HEAD', {cwd: showdown(pin).root, env}).toString().trim();
}

/** Writes data/<formatid>.json and its learnsets from a pin's Showdown (`sleek` by default). */
function exportFormat(formatid, outDir = path.join(ROOT, 'crates', 'engine', 'data'), pin = 'sleek') {
	const pool = legalPool(formatid, pin);
	const meta = {format: pool.format.name, format_id: pool.format.id, game_type: pool.format.gameType, showdown_commit: showdownCommit(pin)};
	const main = {
		meta,
		species: pool.species,
		moves: pool.moves,
		struggle: pool.struggle,
		abilities: pool.abilities,
		items: pool.items,
		natures: pool.natures,
		types: pool.types,
		damage_taken: pool.damage_taken,
		effect_immunities: pool.effect_immunities,
	};
	const files = {
		[path.join(outDir, `${pool.format.id}.json`)]: canonical(main),
		[path.join(outDir, `${pool.format.id}.learnsets.json`)]: canonical({meta, learnsets: pool.learnsets}),
	};
	fs.mkdirSync(outDir, {recursive: true});
	for (const [file, text] of Object.entries(files)) fs.writeFileSync(file, text);
	return {files: Object.keys(files), counts: {
		legal_species: pool.species.filter(s => s.legal).length,
		battle_only_formes: pool.species.filter(s => !s.legal).length,
		moves: pool.moves.length,
		scripted_moves: pool.moves.filter(m => m.scripted).length,
		abilities: pool.abilities.length,
		scripted_abilities: pool.abilities.filter(a => a.scripted).length,
		items: pool.items.length,
		scripted_items: pool.items.filter(i => i.scripted).length,
	}};
}

/**
 * Kinds of nonstandard entry a mod's whole dex keeps: the ones National Dex and the past-gen
 * formats can bring into a battle. CAP, Let's Go, Custom and Future entries stay out.
 */
const KEPT_NONSTANDARD = new Set(['Past', 'Unobtainable', 'Gigantamax', 'Gmax']);

/** Everything a mod knows that a battle on it can meet (engine-all's data). */
function wholeDex(mod) {
	const dex = showdown('all').Dex.mod(mod);
	const kept = x => x.exists && x.gen <= dex.gen && (!x.isNonstandard || KEPT_NONSTANDARD.has(x.isNonstandard));
	const byId = (a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
	// MissingNo. (gen 1's Unobtainable Bird type) is the one species whose type the chart lacks.
	const realTypes = s => s.types.every(t => dex.types.isName(t));
	// A kept Mega Stone's Mega forme is kept whatever its tag: the champions mod keeps Darkranite
	// and Heatranite (Past) while their Megas are Future, and Showdown Mega Evolves them there.
	const megaFormes = new Set(dex.items.all().filter(kept)
		.flatMap(i => Object.values(i.megaStone || {})).map(name => dex.species.get(name).id));
	const species = dex.species.all()
		.filter(s => (kept(s) || (s.exists && megaFormes.has(s.id))) && realTypes(s));
	const moves = dex.moves.all().filter(kept);
	const moveIds = new Set(moves.map(m => m.id));
	const learnsets = {};
	for (const s of species.filter(s => !s.battleOnly)) {
		learnsets[s.id] = [...dex.species.getMovePool(s.id)].filter(id => moveIds.has(id)).sort();
	}
	const types = dex.types.names().filter(t => t !== 'Stellar');
	// Dynamax's data, in the gen 8 mods only (the one gen with Dynamax): a species' G-Max move and
	// whether it can Dynamax at all, and a move's Max Move base power (the Move constructor's
	// table by base power and type when the data gives none).
	const dynamax = dex.gen === 8;
	// Z-Moves' data, in the mods of gen 7 on (the gens with Z-Moves): a move's Z-Move power (the
	// Move constructor's table by base power when the data gives none), or its Z effect.
	const zMoves = dex.gen >= 7;
	return {
		dex,
		// nfe (noise in the Champions pool): Eviolite asks whether the species can still evolve.
		species: species.map(s => ({
			...plain(s), legal: !s.battleOnly, ...(s.nfe ? {nfe: true} : {}),
			...(dynamax && s.canGigantamax ? {canGigantamax: s.canGigantamax} : {}),
			...(dynamax && s.cannotDynamax ? {cannotDynamax: true} : {}),
		})).sort(byId),
		// isZ and isMax (noise in the Champions pool, which has neither) mark the Z-Moves and the
		// Max Moves.
		moves: moves.filter(m => m.id !== 'struggle').map(m => ({
			...effect(m), ...(m.isZ ? {isZ: m.isZ} : {}), ...(m.isMax ? {isMax: m.isMax} : {}),
			...(dynamax && m.maxMove ? {maxMove: {basePower: m.maxMove.basePower}} : {}),
			...(zMoves && m.zMove ? {zMove: m.zMove} : {}),
		})).sort(byId),
		abilities: dex.abilities.all().filter(kept).map(effect).sort(byId),
		// The Z-Crystals' fields (noise in the Champions pool) mark the items Z-Moves need; support
		// refused them until Z-Moves were implemented.
		items: dex.items.all().filter(kept).map(i => ({
			...effect(i),
			...Object.fromEntries(['zMove', 'zMoveType', 'zMoveFrom', 'itemUser']
				.filter(k => i[k] !== undefined).map(k => [k, i[k]])),
		})).sort(byId),
		struggle: effect(dex.moves.get('struggle')),
		// Metronome's pool as the base game's onHit draws from it (gen 9: flagged moves that are
		// standard or Unobtainable, by number, dex order breaking ties).
		metronome: dex.moves.all()
			.filter(m => (!m.isNonstandard || m.isNonstandard === 'Unobtainable') && m.flags['metronome'])
			.sort((a, b) => a.num - b.num).map(m => m.id),
		natures: dex.natures.all().map(n => ({id: n.id, name: n.name, plus: n.plus || null, minus: n.minus || null})).sort(byId),
		types,
		damage_taken: Object.fromEntries(types.map(t => [t, Object.fromEntries(types.map(a => [a, dex.types.get(t).damageTaken[a]]))])),
		effect_immunities: Object.fromEntries(types.map(t => {
			const taken = dex.types.get(t).damageTaken;
			return [t, Object.keys(taken).filter(k => !dex.types.isName(k) && taken[k] === 3).sort()];
		})),
		learnsets,
	};
}

/** Writes data/all/<mod>.json and data/all/<mod>.learnsets.json: a mod's whole dex. */
function exportMod(mod, outDir = path.join(ROOT, 'crates', 'engine-all', 'data', 'all')) {
	const whole = wholeDex(mod);
	const meta = {format: `[mod] ${mod}`, format_id: mod, game_type: 'any', showdown_commit: showdownCommit('all'), mod, gen: whole.dex.gen};
	const main = {
		meta,
		species: whole.species,
		moves: whole.moves,
		struggle: whole.struggle,
		metronome: whole.metronome,
		abilities: whole.abilities,
		items: whole.items,
		natures: whole.natures,
		types: whole.types,
		damage_taken: whole.damage_taken,
		effect_immunities: whole.effect_immunities,
	};
	const files = {
		[path.join(outDir, `${mod}.json`)]: canonical(main),
		[path.join(outDir, `${mod}.learnsets.json`)]: canonical({meta, learnsets: whole.learnsets}),
	};
	fs.mkdirSync(outDir, {recursive: true});
	for (const [file, text] of Object.entries(files)) fs.writeFileSync(file, text);
	return {files: Object.keys(files), counts: {
		species: whole.species.length,
		moves: whole.moves.length,
		abilities: whole.abilities.length,
		items: whole.items.length,
		types: whole.types.length,
	}};
}

/**
 * The mods engine-all runs on. The champions mod's whole dex is for its Custom Games and NatDex
 * Draft, which allow more than Reg M-C; the Reg M-C formats
 * keep a legal-pool file, ALL_POOLS.
 */
const MODS = [
	'gen1', 'gen2', 'gen3', 'gen4', 'gen5', 'gen6', 'gen7', 'gen8', 'gen9',
	'gen9predlc', 'gen8dlc1', 'gen7sm', 'gen6xy', 'gen5bw1', 'gen4pt', 'gen3rs', 'gen3frlg',
	'champions',
];

/**
 * The legal pools engine-all reads beside the whole dexes (crates/engine-all/src/dex.rs DATA):
 * the same files as data/<format>.json, exported from engine-all's pin into data/all/.
 */
const ALL_POOLS = ['gen9championsvgc2026regmc'];

/** Writes engine-all's copies of ALL_POOLS into outDir (data/all/ by default). */
function exportAllPools(outDir = path.join(ROOT, 'crates', 'engine-all', 'data', 'all')) {
	return ALL_POOLS.map(format => exportFormat(format, outDir, 'all'));
}

module.exports = {exportFormat, legalPool, exportMod, wholeDex, exportAllPools, MODS, ALL_POOLS};

if (require.main === module) {
	if (process.argv[2] === '--mod') {
		const mods = process.argv[3] === 'all' ? MODS : [process.argv[3]];
		for (const mod of mods) console.log(mod, JSON.stringify(exportMod(mod, process.argv[4]).counts));
		if (mods.includes('champions')) {
			for (const pool of exportAllPools(process.argv[4])) console.log(path.basename(pool.files[0]), JSON.stringify(pool.counts));
		}
	} else {
		const result = exportFormat(process.argv[2] || require('../regulation').FORMAT, process.argv[3]);
		console.log(JSON.stringify(result, null, 2));
	}
}
