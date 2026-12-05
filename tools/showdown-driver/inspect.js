'use strict';
/**
 * Looks inside Showdown while it plays a saved battle job (`{"setup": ..., "choices": [...]}`, as
 * the tests' SAVE_JOB hook writes it), for chasing a divergence from the engine. Steps count the
 * choice pairs from 1, as the comparison tests report them.
 *
 *   node tools/showdown-driver/inspect.js log JOB [FIRST] [LAST]
 *       The protocol log of steps FIRST to LAST (default: all).
 *   node tools/showdown-driver/inspect.js state JOB STEP [SPECIES ...]
 *       After STEP: each Pokémon's (or the named species') HP, boosts, stored stats, ability,
 *       item, volatiles and types; then the field, and each side's side and slot conditions.
 *   node tools/showdown-driver/inspect.js trace JOB STEP WHAT [EVENT,...]
 *       While STEP runs. WHAT is one of:
 *       random    each random and randomChance call (not sample/shuffle) and what it returns.
 *       targets   getTarget and getRandomTarget calls and what they return.
 *       residual  every handler list speedSort sorts (order, speed, sub-order), and each
 *                 faintMessages call: shows the residual order and when faints are processed.
 *       sorts     every speedSort of two or more handlers, with the event it belongs to.
 *       events    each runEvent of the listed events (comma-separated): target, source, relay
 *                 value in and out, and the handlers gathered.
 *       active    activeTarget and activePokemon at each ModifyBoost (Unaware's view).
 *       debug     the battle's debug messages along with the log.
 *   node tools/showdown-driver/inspect.js handlers EVENT [EVENT ...]
 *       Every Champions ability and item handling the events (on, onSource, onAny, onAlly, onFoe),
 *       with its priority, order and sub-order.
 */
const driver = require('./driver');

function play(job, last, before) {
	const battle = driver.createBattle(job.setup);
	const state = {step: 0};
	if (before) before(battle, state);
	for (const pair of job.choices.slice(0, last)) {
		state.step++;
		const ok = battle.sides.every(
			(side, i) => !pair[i] || side.choose(driver.choiceToShowdown(side, pair[i]))
		);
		if (!ok || !battle.allChoicesDone()) {
			console.log(`step ${state.step}: Showdown rejected a choice`);
			break;
		}
		const at = battle.log.length;
		battle.commitChoices();
		if (state.onStep) state.onStep(battle.log.slice(at));
	}
	return battle;
}

function holder(h) {
	const e = h.effectHolder;
	return e ? (e.name || e.id || '') : '';
}

function describe(h) {
	const name = h.effect ? (h.effect.name || h.effect.id) : '?';
	return `${name}@${holder(h)} order ${h.order} pri ${h.priority} spe ${h.speed} sub ${h.subOrder}`;
}

function log(job, first = 1, last = job.choices.length) {
	play(job, last, (battle, state) => {
		state.onStep = lines => {
			if (state.step < first) return;
			console.log(`--- step ${state.step}`);
			for (const line of lines) {
				if (!line.startsWith('|t:') && !line.startsWith('|split') && line !== '|') console.log(line);
			}
		};
	});
}

function stateAt(job, step, species) {
	const battle = play(job, step);
	for (const side of battle.sides) {
		for (const p of side.pokemon) {
			if (species.length && !species.includes(p.species.id)) continue;
			console.log(side.id, p.species.id, `${p.hp}/${p.maxhp}`, p.status || '-',
				JSON.stringify(p.boosts), JSON.stringify(p.storedStats), p.ability, p.item || '-',
				Object.keys(p.volatiles).join(',') || '-', p.getTypes().join('/'),
				p.isActive ? `active speed ${p.speed}` : '');
		}
	}
	console.log('field', battle.field.weather || '-', battle.field.terrain || '-',
		Object.keys(battle.field.pseudoWeather).join(',') || '-');
	for (const side of battle.sides) {
		const slots = side.slotConditions.map(conditions => Object.entries(conditions)
			.map(([id, state]) => `${id}(${state.duration ?? '-'})`).join(',') || '-');
		console.log(side.id, 'side', Object.keys(side.sideConditions).join(',') || '-',
			'slots', slots.join(' | '));
	}
}

function trace(job, step, what, events) {
	play(job, step, (battle, state) => {
		const now = () => state.step === step;
		switch (what) {
		case 'random': {
			const random = battle.random.bind(battle);
			battle.random = (m, n) => {
				const v = random(m, n);
				if (now()) console.log('random', m, n ?? '', '->', v);
				return v;
			};
			const chance = battle.randomChance.bind(battle);
			battle.randomChance = (a, b) => {
				const v = chance(a, b);
				if (now()) console.log('randomChance', a, b, '->', v);
				return v;
			};
			break;
		}
		case 'targets': {
			const getTarget = battle.getTarget.bind(battle);
			battle.getTarget = (p, m, loc, orig) => {
				const t = getTarget(p, m, loc, orig);
				if (now()) console.log('getTarget', p.name, m.id || m, 'loc', loc, 'original', orig?.name, '->', t?.name);
				return t;
			};
			const random = battle.getRandomTarget.bind(battle);
			battle.getRandomTarget = (p, m) => {
				const t = random(p, m);
				if (now()) console.log('  getRandomTarget', p.name, m.id || m, '->', t?.name);
				return t;
			};
			break;
		}
		case 'residual':
		case 'sorts': {
			const speedSort = battle.speedSort.bind(battle);
			battle.speedSort = (list, cmp) => {
				if (now() && list.length > (what === 'sorts' ? 1 : 0) && list[0]?.effectHolder) {
					console.log(`speedSort (${battle.event?.id ?? '-'}):`, list.map(describe).join(' | '));
				}
				return speedSort(list, cmp);
			};
			if (what === 'residual') {
				// faintMessages, renamed resolveFaints at Showdown 437926906.
				const name = battle.resolveFaints ? 'resolveFaints' : 'faintMessages';
				const resolve = battle[name].bind(battle);
				battle[name] = (...args) => {
					if (now()) {
						const queue = battle.faintQueue.map(f => f.target.name).join(',');
						console.log(`${name} (ended before: ${battle.ended}; queue: ${queue})`, JSON.stringify(args));
					}
					return resolve(...args);
				};
			}
			break;
		}
		case 'events': {
			const runEvent = battle.runEvent.bind(battle);
			battle.runEvent = (id, target, source, effect, relay, ...rest) => {
				const handlers = now() && events.includes(id) ?
					battle.findEventHandlers(target, id, source?.getStat ? source : null).map(describe) : null;
				const out = runEvent(id, target, source, effect, relay, ...rest);
				if (handlers) {
					console.log(id, target?.name, source?.name, JSON.stringify(relay), '->', JSON.stringify(out));
					console.log('   ', handlers.join(' | ') || '(no handlers)');
				}
				return out;
			};
			break;
		}
		case 'active': {
			const runEvent = battle.runEvent.bind(battle);
			battle.runEvent = (id, target, ...rest) => {
				if (now() && id === 'ModifyBoost' && battle.activePokemon) {
					console.log('ModifyBoost on', target?.name, 'activeTarget', battle.activeTarget?.name,
						'activePokemon', battle.activePokemon?.name, JSON.stringify(rest[2]));
				}
				return runEvent(id, target, ...rest);
			};
			break;
		}
		case 'debug':
			state.onStep = lines => {
				if (now()) for (const line of lines) if (line !== '|') console.log(line);
			};
			battle.debugMode = true;
			break;
		default:
			throw new Error(`unknown trace ${what}`);
		}
	});
}

function handlers(events) {
	const {Dex} = require(driver.SHOWDOWN);
	const dex = Dex.mod('champions');
	for (const kind of ['abilities', 'items']) {
		for (const e of dex[kind].all()) {
			for (const ev of events) {
				for (const prefix of ['', 'Source', 'Any', 'Ally', 'Foe']) {
					const cb = `on${prefix}${ev}`;
					if (e[cb] === undefined) continue;
					console.log(kind, e.id, cb, 'priority', e[`${cb}Priority`] ?? 0,
						'order', e[`${cb}Order`] ?? '-', 'sub-order', e[`${cb}SubOrder`] ?? '-');
				}
			}
		}
	}
}

const [command, ...args] = process.argv.slice(2);
const job = () => JSON.parse(require('fs').readFileSync(args[0], 'utf8'));
switch (command) {
case 'log':
	log(job(), args[1] ? +args[1] : undefined, args[2] ? +args[2] : undefined);
	break;
case 'state':
	stateAt(job(), +args[1], args.slice(2));
	break;
case 'trace':
	trace(job(), +args[1], args[2], (args[3] || '').split(','));
	break;
case 'handlers':
	handlers(args);
	break;
default:
	console.error('usage: inspect.js log|state|trace|handlers ... (see the comment at the top)');
	process.exit(1);
}
