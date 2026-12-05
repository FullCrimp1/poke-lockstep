'use strict';
/**
 * Showdown driver: runs a battle in the pinned Pokémon Showdown from a BattleSetup and a list of
 * choices, and writes a StateDump after every decision point.
 *
 * Input (stdin, JSON):  {"setup": BattleSetup, "choices": [[p1Choice | null, p2Choice | null], ...]}
 * Output (stdout, JSON): {"dumps": [StateDump, ...], "decisions": [Decision, ...], "error": string | null}
 *
 * Batch form, to avoid starting Node once per battle:
 * Input {"batch": [input, ...]}  ->  Output {"results": [output, ...]}
 *
 * Team validation, through Showdown's validator for the format:
 * Input {"validate": [{"format", "team": [PokemonSet]} | {"format", "text": exported team}, ...]}
 * Output {"validated": [{"problems": [string] | null, "team": [PokemonSet]}, ...]}
 * "text" is read by Showdown's own Teams.import. "team" is the team as the validator left it
 * (a Mega forme becomes its base forme, the level is adjusted), whether or not it had problems.
 *
 * Random teams, from Showdown's own generator for a random format (Random Battle, Factory,
 * Challenge Cup), seeded so the same seed gives the same team:
 * Input {"randteams": [{"format", "seed": [n, n, n, n]}, ...]}  ->  Output {"teams": [[PokemonSet], ...]}
 *
 * dumps[0] and decisions[0] describe the battle before any choice; entry k + 1 follows choices[k].
 * All JSON shapes match the battle-api crate. On a rejected choice the driver stops and reports it
 * in "error", keeping everything produced so far.
 */

const fs = require('fs');
const path = require('path');

// Node's on-disk cache of compiled modules: loading Showdown is a few percent of a batch. It only
// skips recompiling unchanged files, so results cannot change.
require('module').enableCompileCache?.();

/**
 * The built Showdown's sim: SHOWDOWN_DIST's (crates/oracle passes the pin of the engine it
 * checks), or the SHOWDOWN_PIN pin's (`sleek` by default) as tools/showdown-root.js finds it.
 */
function showdownDir() {
	if (process.env.SHOWDOWN_DIST) return path.join(process.env.SHOWDOWN_DIST, 'sim');
	return path.join(require('../showdown-root').showdownRoot(), 'dist', 'sim');
}

const SHOWDOWN = showdownDir();
const {Battle} = require(SHOWDOWN);
const {PRNG} = require(path.join(SHOWDOWN, 'prng'));

const DUMP_VERSION = 8;
const MAX_U32 = 2 ** 32 - 1;

/**
 * A PRNG whose generator always returns the same 32-bit value. Every draw in Showdown goes through
 * `floor(next * n / 2^32)`, so 0 gives the lowest value of every range and 2^32 - 1 the highest.
 * This is exactly ChanceMode::Min and ChanceMode::Max.
 */
class ForcedPRNG extends PRNG {
	constructor(value) {
		super();
		this.forcedValue = value;
		this.rng = {
			next: () => value,
			getSeed: () => `forced,${value}`,
			setSeed: () => {},
		};
	}

	clone() {
		return new ForcedPRNG(this.forcedValue);
	}
}

function prngFor(chance) {
	switch (chance.mode) {
	case 'min': return new ForcedPRNG(0);
	case 'max': return new ForcedPRNG(MAX_U32);
	case 'seeded': {
		// Showdown's Gen 5 seed is four 16-bit words; derive them from the 64-bit seed. JSON numbers
		// above 2^53 have already lost bits, which would silently desynchronise the two engines.
		if (!Number.isSafeInteger(chance.seed)) {
			throw new Error(`seed ${chance.seed} is not exactly representable; use one below 2^53`);
		}
		const seed = BigInt(chance.seed);
		const words = [0n, 16n, 32n, 48n].map(shift => Number((seed >> shift) & 0xffffn));
		return new PRNG(words.join(','));
	}
	default: throw new Error(`unknown chance mode ${JSON.stringify(chance)}`);
	}
}

/** A battle-api Stats object as a Showdown stats table, `fill` for a missing stat. */
function statsTable(stats, fill) {
	const value = stat => (stats && typeof stats[stat] === 'number' ? stats[stat] : fill);
	return {hp: value('hp'), atk: value('atk'), def: value('def'), spa: value('spa'), spd: value('spd'), spe: value('spe')};
}

/**
 * A battle-api PokemonSet as Showdown's. The set's extras (evs, ivs, tera_type, gigantamax,
 * dynamax_level, happiness, hidden_power_type, tera_captain) are used when present; otherwise, as for every
 * Champions set, the stat points are the EVs (Showdown keeps them in `evs`), every IV is 31, the
 * level is 50 when missing, and Showdown's own defaults apply to the rest.
 */
function toShowdownSet(set) {
	const out = {
		name: set.species,
		species: set.species,
		item: set.item || '',
		ability: set.ability,
		moves: set.moves,
		nature: set.nature,
		gender: set.gender || '',
		level: set.level || 50,
		evs: statsTable(set.evs || set.stat_points, 0),
		ivs: statsTable(set.ivs, 31),
	};
	if (set.tera_type) out.teraType = set.tera_type;
	if (set.gigantamax) out.gigantamax = true;
	if (typeof set.dynamax_level === 'number') out.dynamaxLevel = set.dynamax_level;
	if (typeof set.happiness === 'number') out.happiness = set.happiness;
	if (set.hidden_power_type) out.hpType = set.hidden_power_type;
	// Draft Factory's onBegin: only a set marked teraCaptain keeps canTerastallize.
	if (set.tera_captain) out.teraCaptain = true;
	return out;
}

/**
 * The inverse of toShowdownSet, for a set the validator has changed. In the champions mod the
 * EVs are stat points, so the set comes back exactly as before the extras existed; in any other
 * mod they come back as `evs` (with the IVs when any is not 31, and the other extras Showdown
 * set), and the stat points stay empty.
 */
function fromShowdownSet(set, champions = true) {
	const evs = statsTable(set.evs, 0);
	const out = {
		species: set.species,
		item: set.item || null,
		ability: set.ability,
		moves: set.moves,
		nature: set.nature,
		stat_points: champions ? evs : statsTable(null, 0),
		level: set.level,
		gender: set.gender || null,
	};
	if (champions) return out;
	out.evs = evs;
	const ivs = statsTable(set.ivs, 31);
	if (Object.values(ivs).some(iv => iv !== 31)) out.ivs = ivs;
	if (set.teraType) out.tera_type = set.teraType;
	if (set.gigantamax) out.gigantamax = true;
	if (typeof set.dynamaxLevel === 'number') out.dynamax_level = set.dynamaxLevel;
	if (typeof set.happiness === 'number') out.happiness = set.happiness;
	if (set.hpType) out.hidden_power_type = set.hpType;
	if (set.teraCaptain) out.tera_captain = true;
	return out;
}

/** Runs Showdown's validator on one team (see the header for the shapes). */
function validate(input) {
	const {TeamValidator} = require(path.join(SHOWDOWN, 'team-validator'));
	const {Teams} = require(path.join(SHOWDOWN, 'teams'));
	const team = input.text !== undefined ? Teams.import(input.text) : input.team.map(toShowdownSet);
	const validator = TeamValidator.get(input.format);
	const problems = validator.validateTeam(team);
	const champions = validator.format.mod === 'champions';
	return {problems: problems || null, team: team.map(set => fromShowdownSet(set, champions))};
}

/**
 * One team from Showdown's generator for a random format, seeded by four 16-bit numbers (a Gen 5
 * generator seed, apart from any battle's).
 */
function randteam(input) {
	const {Teams} = require(path.join(SHOWDOWN, 'teams'));
	if (!Array.isArray(input.seed) || input.seed.length !== 4) {
		throw new Error(`randteams needs a seed of four numbers, got ${JSON.stringify(input.seed)}`);
	}
	const {Dex} = require(SHOWDOWN);
	const champions = Dex.formats.get(input.format).mod === 'champions';
	// Random sets leave the nature out, which Showdown reads as neutral, as Hardy is; Draft
	// Factory's leave the level out, which the Pokemon constructor reads as 100.
	return Teams.generate(input.format, {seed: input.seed.join(',')})
		.map(set => fromShowdownSet({...set, nature: set.nature || 'Hardy', level: set.level || 100}, champions));
}

function createBattle(setup) {
	const battle = new Battle({formatid: setup.format, prng: prngFor(setup.chance)});
	// A random format's battle has a team generator even when the teams are given: Battle
	// Factory's onBegin names its tier from it (only a message; the generator draws nothing from
	// the battle's PRNG).
	if (battle.format.team) {
		const {Teams} = require(path.join(SHOWDOWN, 'teams'));
		battle.teamGenerator = Teams.getGenerator(battle.format, [0, 0, 0, 0]);
	}
	battle.setPlayer('p1', {name: 'p1', team: setup.teams[0].map(toShowdownSet)});
	battle.setPlayer('p2', {name: 'p2', team: setup.teams[1].map(toShowdownSet)});
	// Before team preview, side.pokemon is in submitted order. Tag each Pokémon with its index so
	// dumps and switch choices can refer to it after Showdown reorders and trims the list.
	for (const side of battle.sides) {
		side.pokemon.forEach((pokemon, index) => { pokemon.teamIndex = index; });
	}
	return battle;
}

function slotToShowdown(side, action) {
	if (action === 'pass') return 'pass';
	if (action.move) {
		const {index, target, gimmick} = action.move;
		let text = `move ${index + 1}`;
		if (target) text += ` ${target}`;
		if (gimmick === 'mega') text += ' mega';
		if (gimmick === 'tera') text += ' terastallize';
		if (gimmick === 'dynamax') text += ' dynamax';
		if (gimmick === 'z_move') text += ' zmove';
		if (gimmick === 'ultra_burst') text += ' ultra';
		return text;
	}
	if (action.switch) {
		const position = side.pokemon.findIndex(p => p.teamIndex === action.switch.team_index);
		if (position < 0) throw new Error(`team index ${action.switch.team_index} was not brought`);
		return `switch ${position + 1}`;
	}
	throw new Error(`unknown slot action ${JSON.stringify(action)}`);
}

function choiceToShowdown(side, choice) {
	if (choice.team) return `team ${choice.team.map(i => i + 1).join(',')}`;
	if (choice.slots) {
		return choice.slots.slice(0, side.active.length).map(a => slotToShowdown(side, a)).join(', ');
	}
	throw new Error(`unknown choice ${JSON.stringify(choice)}`);
}

function decisionOf(battle) {
	if (battle.ended) {
		const winner = battle.winner === 'p1' ? 'p1' : battle.winner === 'p2' ? 'p2' : null;
		return {ended: {winner}};
	}
	const requests = battle.sides.map(side => side.activeRequest);
	if (requests.some(r => r && r.teamPreview)) return 'team_preview';
	if (requests.some(r => r && r.forceSwitch)) {
		const needs = r => !!(r && r.forceSwitch && r.forceSwitch.some(Boolean));
		return {switch: {p1: needs(requests[0]), p2: needs(requests[1])}};
	}
	return 'turn';
}

// Each condition with the integer fields of its effect state; effectOrder is a global counter.
function dumpConditions(conditions) {
	const out = {};
	for (const id of Object.keys(conditions).sort()) {
		const fields = {};
		for (const [key, value] of Object.entries(conditions[id])) {
			if (key !== 'effectOrder' && Number.isInteger(value)) fields[key] = value;
		}
		out[id] = fields;
	}
	return out;
}

function dumpVolatiles(pokemon) {
	return dumpConditions(pokemon.volatiles);
}

function dumpPokemon(pokemon) {
	const boosts = {};
	for (const [stat, stage] of Object.entries(pokemon.boosts)) {
		if (stage) boosts[stat] = stage;
	}
	// Hidden status counters; Showdown leaves statusState stale after fainting, so skip it then.
	const statusState = {};
	if (pokemon.status && pokemon.status !== 'fnt') {
		for (const key of ['time', 'startTime', 'stage']) {
			if (typeof pokemon.statusState[key] === 'number') statusState[key] = pokemon.statusState[key];
		}
	}
	return {
		species: pokemon.species.id,
		hp: pokemon.hp,
		max_hp: pokemon.maxhp,
		status: pokemon.status || null,
		status_state: statusState,
		boosts,
		volatiles: dumpVolatiles(pokemon),
		volatile_order: Object.keys(pokemon.volatiles),
		pp: pokemon.moveSlots.map(slot => slot.pp),
		item: pokemon.item || null,
		ability: pokemon.ability,
		can_mega_evo: !!pokemon.canMegaEvo,
		// Gen 9's, left out when empty so other formats' dumps stay as they were.
		...(pokemon.terastallized ? {terastallized: pokemon.terastallized} : {}),
		...(pokemon.canTerastallize ? {can_terastallize: true} : {}),
		// Gen 1's (sim/pokemon.ts declares it only then).
		...(pokemon.modifiedStats ? {modified_stats: {...pokemon.modifiedStats}} : {}),
	};
}

function dumpSide(side) {
	const pokemon = {};
	for (const p of side.pokemon) pokemon[p.teamIndex] = dumpPokemon(p);
	const conditions = {};
	for (const [id, state] of Object.entries(side.sideConditions)) {
		// Turns remaining, or for a hazard (no duration) its layers (0 for one-layer hazards).
		conditions[id] = state.duration ?? state.layers ?? 0;
	}
	return {
		pokemon,
		active: side.active.map(p => (p ? p.teamIndex : null)),
		conditions,
		slot_conditions: side.slotConditions.map(dumpConditions),
	};
}

function dump(battle) {
	const field = battle.field;
	return {
		version: DUMP_VERSION,
		turn: battle.turn,
		sides: battle.sides.map(dumpSide),
		field: {
			weather: field.weather || null,
			terrain: field.terrain || null,
			pseudo_weather: Object.fromEntries(Object.entries(field.pseudoWeather)
				.map(([id, state]) => [id, state.duration ?? null])),
		},
	};
}

function choose(battle, side, choice) {
	const text = choiceToShowdown(side, choice);
	if (!side.choose(text)) {
		throw new Error(`${side.id} choice "${text}" rejected: ${side.choice.error}`);
	}
}

/** Runs one battle. Never throws for bad choices; reports them in `error`. */
function run(input) {
	const battle = createBattle(input.setup);
	const dumps = [dump(battle)];
	const decisions = [decisionOf(battle)];
	let error = null;
	try {
		for (const pair of input.choices) {
			if (battle.ended) throw new Error('choices given after the battle ended');
			battle.sides.forEach((side, i) => {
				if (pair[i]) choose(battle, side, pair[i]);
			});
			if (!battle.allChoicesDone()) throw new Error('a needed player made no choice');
			battle.commitChoices();
			dumps.push(dump(battle));
			decisions.push(decisionOf(battle));
		}
	} catch (e) {
		error = e.message;
	}
	// The battle's protocol log as player 1 reads it (to show a position in Showdown's viewer):
	// each `|split|<side>` pair keeps p1's private line, else the public one.
	if (input.log) return {dumps, decisions, error, log: playerLog(battle.log, 'p1')};
	return {dumps, decisions, error};
}

function playerLog(lines, side) {
	const out = [];
	for (let i = 0; i < lines.length; i++) {
		const split = /^\|split\|(p\d)$/.exec(lines[i]);
		if (!split) {
			out.push(lines[i]);
			continue;
		}
		out.push(split[1] === side ? lines[i + 1] : lines[i + 2]);
		i += 2;
	}
	return out;
}

module.exports = {run, validate, randteam, toShowdownSet, fromShowdownSet, choiceToShowdown, createBattle, dump, decisionOf, SHOWDOWN};

if (require.main === module) {
	let text = '';
	process.stdin.setEncoding('utf8');
	process.stdin.on('data', chunk => { text += chunk; });
	process.stdin.on('end', () => {
		const input = JSON.parse(text);
		let output;
		if (input.validate) output = {validated: input.validate.map(validate)};
		else if (input.randteams) output = {teams: input.randteams.map(randteam)};
		else if (input.batch) output = {results: input.batch.map(run)};
		else output = run(input);
		process.stdout.write(JSON.stringify(output) + '\n');
	});
}
