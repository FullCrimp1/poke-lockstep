'use strict';
/**
 * The formats engine-all plays, from the pinned Showdown's
 * config/formats.ts, with the battle rules each one runs.
 *
 *   node tools/datagen/formats.js
 *
 * Writes data/all/formats.json: per format its id, name, mod, gen, game type, team sizes, level
 * rules, whether it has team preview and random teams, and its battle rules (the rules that
 * change what happens in a battle; the rest only validate teams or add messages). Every rule an
 * in-scope format uses must be classified below: an unclassified one stops the export, so a new
 * Showdown rule is noticed.
 */

const fs = require('fs');
const path = require('path');
const {MODS} = require('./export');

const ROOT = path.join(__dirname, '..', '..');
// engine-all's Showdown pin (vendor/showdown-all).
const SHOWDOWN = require('../showdown-root').showdownRoot('all');
const {Dex} = require(path.join(SHOWDOWN, 'dist', 'sim'));
const {Formats} = require(path.join(SHOWDOWN, 'dist', 'config', 'formats'));

/** Rules that change a battle (read at the pin de9d7f9: their handlers or the sim's ruleTable checks). */
const BATTLE_RULES = {
	teampreview: 'team preview before turn 1 (onTeamPreview)',
	pickedteamsize: 'how many Pokémon each player brings',
	sleepclausemod: 'onSetStatus: a second foe cannot be put to sleep',
	freezeclausemod: 'onSetStatus: a second foe cannot be frozen',
	endlessbattleclause: 'sim/battle.ts maybeTriggerEndlessBattleClause',
	terastalclause: 'onBegin: no Pokémon can Terastallize',
	dynamaxclause: 'onBegin: every side has used its Dynamax',
	natdexmod: 'onBegin: Megas, Primals and Ultra Necrozma cannot Terastallize',
	megarayquazaclause: 'onBegin: Rayquaza cannot Mega Evolve',
	pastmegas: 'canMegaEvo: a Mega that needs a move (Rayquaza) with +tag:past or +tag:future',
	illusionlevelmod: 'Illusion copies the level shown (data/abilities.ts)',
	beatupnicknamesmod: 'gens 3-4 Beat Up (data/mods/gen3, gen4 moves.ts)',
	levelclausemod: 'champions statModify: the mainline formula at the set level (Champions Random Battles)',
	// From formats' own handlers (FORMAT_HANDLERS).
	teracaptain: 'Draft Factory: only sets marked teraCaptain can Terastallize',
	restrictedpick: 'VGC 2010 onChooseTeam: at most two restricted Pokémon brought',
	// From the format's own `battle` (BATTLE_OVERRIDES).
	mathtrunc: 'battle.trunc is Math.trunc: no 8-, 13- or 16-bit truncation (Custom Games)',
};

/** Rules that only validate teams, set choice limits or add messages (handlers read at the pin). */
const OTHER_RULES = new Set([
	'potd', 'speciesclause', 'hppercentagemod', 'cancelmod', 'blitz', 'ohkoclause',
	'evasionitemsclause', 'evasionmovesclause', 'evasionabilitiesclause', 'sleepmovesclause',
	'sametypeclause', 'itemclause', 'gravitysleepclause', 'openteamsheets', 'forceopenteamsheets',
	'evasionclause', 'accuracymovesclause', 'samecolorclause', 'batonpassstatclause',
	'batonpassstattrapclause', 'oneboostpasserclause', 'switchpriorityclausemod', 'abilityclause',
	'speciesrevealclause', 'formeclause', 'cfzclause', 'teamtypepreview', 'zmoveclause',
	'datapreview', 'desyncclausemod', 'speedpassclause', 'pomegglitchclause', 'batonpassclause',
	'deoxyscamouflageclausemod', 'onebatonpassclause', 'exacthpmod', 'eventmovesclause',
	'teratypepreview',
	// The champions mod's Standard Draft: onBegin sets reportPercentages (HP shown in percent).
	'standarddraft',
]);

/**
 * Formats with handlers of their own, read at the pin: the battle rule each amounts to, or null
 * for handlers that only add messages.
 */
const FORMAT_HANDLERS = {
	gen9battlefactory: null,
	gen8battlefactory: null,
	gen7battlefactory: null,
	gen6battlefactory: null,
	gen9draftfactory: 'teracaptain',
	gen4vgc2010: 'restrictedpick',
};

/** Handlers that run only in team validation, never in a battle. */
const VALIDATION = /^(onValidate|onChangeSet|checkCanLearn|validateSet|validateTeam|onValidateRule)/;

/** Sections of config/formats.ts with in-scope formats; within them, the exclusions below. */
const SECTIONS = new Set([
	'Featured Tiers', 'Past VGC Regulations', 'S/V Singles', 'S/V Doubles', 'Champions', 'Unofficial Metagames', 'Draft', 'Ladder Spotlight',
	'National Dex', 'National Dex Other Tiers', 'Randomized Metas', 'Past Gens OU',
	'Past Gens Doubles OU', 'Sw/Sh Singles', 'Sw/Sh Doubles', 'US/UM Singles', 'US/UM Doubles',
	'OR/AS Singles', 'OR/AS Doubles/Triples', 'B2/W2 Singles', 'B2/W2 Doubles', 'DPP Singles',
	'DPP Doubles', 'Past Generations',
]);

/**
 * Out of scope by name: no hackmons, OMs or CAP. 9 for 9 Random Battle (at 035c1a1f3) brings
 * nine Pokémon, more than the engine's MAX_TEAM of 6, as Champions Roster Ranch Rumble (at
 * 7aa073fb2) brings ten; Camomons and Typemons are OMs.
 */
const EXCLUDED = /CAP|Hackmons|\bAAA\b|Almost Any Ability|STABmons|\bBH\b|Godly Gift|Mix and Mega|Chimera|Mayhem|Broken Cup|Metronome Battle|Bad 'n Boosted|Force of the Fallen|Statmons|Camove Chaos|Alphabet Cup|Cross Evolution|Convergence|9 for 9|Camomons|Typemons|Roster Ranch Rumble/;

/** Every format on the champions mod is in scope; championsregmb is not. */
function inScope(format, section) {
	if (!SECTIONS.has(section) || EXCLUDED.test(format.name)) return false;
	if (!['singles', 'doubles'].includes(format.gameType)) return false;
	return format.mod === 'champions' || MODS.includes(format.mod);
}

/** A format's entry, or an error naming an unclassified rule. */
function entry(format) {
	const ruleTable = Dex.formats.getRuleTable(format);
	// Rules as the battle reads them: its mod's own (sim/battle.ts: this.dex.formats), so the
	// champions mod's Level Clause Mod, Standard Draft and NatDex Mod are its versions.
	const dex = Dex.forFormat(format);
	const battleRules = [];
	for (const [name] of ruleTable) {
		if (/^[-*!]/.test(name)) continue;
		const id = name.replace(/^\+/, '');
		const rule = dex.formats.get(id);
		if (!rule.exists || rule.effectType !== 'Rule' && rule.effectType !== 'ValidatorRule') continue;
		// The champions mod's NatDex Mod only validates: no onBegin (Champions has no Tera).
		if (id === 'natdexmod' && !rule.onBegin) continue;
		if (BATTLE_RULES[id]) {
			battleRules.push(id);
		} else if (!OTHER_RULES.has(id)) {
			const handlers = Object.keys(rule).filter(k => typeof rule[k] === 'function' && !VALIDATION.test(k));
			if (handlers.length) {
				throw new Error(`${format.id}: rule ${id} (${handlers.join(', ')}) is not classified in formats.js`);
			}
		}
	}
	if (ruleTable.pickedTeamSize && !battleRules.includes('pickedteamsize')) battleRules.push('pickedteamsize');
	// sim/battle-actions.ts canMegaEvo (and the champions mod's): Mega Rayquaza after gen 7.
	if (ruleTable.has('+tag:past') || ruleTable.has('+tag:future')) battleRules.push('pastmegas');
	const own = Object.keys(format).filter(k => typeof format[k] === 'function' && !VALIDATION.test(k));
	if (own.length && !(format.id in FORMAT_HANDLERS)) {
		throw new Error(`${format.id}: the format's own handlers (${own.join(', ')}) are not classified in formats.js`);
	}
	if (FORMAT_HANDLERS[format.id]) battleRules.push(FORMAT_HANDLERS[format.id]);
	// BATTLE_OVERRIDES: a format's `battle` replaces the Battle's own methods (sim/battle.ts:
	// Object.assign(this, format.battle)). The Custom Games' `trunc: Math.trunc` drops the bit
	// widths of trunc(num, bits): speed (13), natures and damage (16), the overflowed turn (8).
	if (format.battle) {
		const keys = Object.keys(format.battle);
		if (keys.join() !== 'trunc' || format.battle.trunc !== Math.trunc) {
			throw new Error(`${format.id}: the format's battle overrides (${keys.join(', ')}) are not classified in formats.js`);
		}
		battleRules.push('mathtrunc');
	}
	return {
		id: format.id,
		name: format.name,
		mod: format.mod,
		gen: dex.gen,
		game_type: format.gameType,
		random_teams: !!format.team,
		// The Team Preview rule's onTeamPreview, or the format's own (Draft Factory runs '!Team
		// Preview' with an onTeamPreview that still makes the teampreview request: runPickTeam).
		team_preview: ruleTable.has('teampreview') || !!format.onTeamPreview,
		max_team_size: ruleTable.maxTeamSize,
		picked_team_size: ruleTable.pickedTeamSize || null,
		max_level: ruleTable.maxLevel,
		default_level: ruleTable.defaultLevel,
		adjust_level: ruleTable.adjustLevel || null,
		adjust_level_down: ruleTable.adjustLevelDown || null,
		battle_rules: battleRules.sort(),
	};
}

function inScopeFormats() {
	const out = [];
	let section = '';
	for (const raw of Formats) {
		if (raw.section) section = raw.section;
		if (!raw.name) continue;
		const format = Dex.formats.get(raw.name);
		if (format.exists && inScope(format, section)) out.push(entry(format));
	}
	return out.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

function exportFormats(outDir = path.join(ROOT, 'crates', 'engine-all', 'data', 'all')) {
	const formats = inScopeFormats();
	const file = path.join(outDir, 'formats.json');
	fs.mkdirSync(outDir, {recursive: true});
	fs.writeFileSync(file, JSON.stringify({battle_rules: BATTLE_RULES, formats}, null, '\t') + '\n');
	return {file, formats};
}

module.exports = {exportFormats, inScopeFormats, BATTLE_RULES};

if (require.main === module) {
	const {formats} = exportFormats();
	const byMod = {};
	for (const f of formats) byMod[f.mod] = (byMod[f.mod] || 0) + 1;
	console.log(`${formats.length} formats:`, JSON.stringify(byMod));
}
