-- A store as an earlier service has left it: its own code over the rig of roomrig.rs, two rooms and three jobs of a bot (all of it invented). In rm_0123456789ab a request with asks, one to everyone with a silent bot and a late answer,
-- one that stands on the money of the day; in rm_b a turn its bot has not ended, and a press of ■ that is not carried out; Lira was deleted. Written once (python sqlite3, iterdump) and never changed: store.rs holds the new columns against it.
BEGIN TRANSACTION;
CREATE TABLE bot_inbox (n INTEGER PRIMARY KEY AUTOINCREMENT, workspace TEXT NOT NULL, bot TEXT NOT NULL, chat TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL, request_id TEXT, state TEXT NOT NULL, tries INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL, why TEXT, error TEXT, legacy INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, done_at INTEGER, retry_of INTEGER, scheduled TEXT, size INTEGER NOT NULL DEFAULT 0, run INTEGER, ends INTEGER NOT NULL DEFAULT 0, heard_at INTEGER, preview TEXT, common INTEGER NOT NULL DEFAULT 0);
INSERT INTO "bot_inbox" VALUES(1798540111631,'orbit-api','a1b2c3d4e5f6','5e550001-0000-4000-8000-000000000000','room','null','rt:1','delivered',0,1798540111767,NULL,NULL,0,1798540111767,1798540122767,1798540122767,NULL,NULL,1187,NULL,0,NULL,'{"by":"owner","text":""}',0);
INSERT INTO "bot_inbox" VALUES(1798540111632,'orbit-api','b1b2c3d4e5f6','5e550002-0000-4000-8000-000000000000','room','null','rt:2','delivered',0,1798540144767,NULL,NULL,0,1798540144767,1798540144767,1798540144767,NULL,NULL,1686,NULL,0,NULL,'{"by":"a1b2c3d4e5f6","text":""}',0);
INSERT INTO "bot_inbox" VALUES(1798540111633,'orbit-api','c1b2c3d4e5f6','5e550003-0000-4000-8000-000000000000','room','null','rt:3','delivered',0,1798540144767,NULL,NULL,0,1798540144767,1798540144767,1798540144767,NULL,NULL,1686,NULL,0,NULL,'{"by":"a1b2c3d4e5f6","text":""}',0);
INSERT INTO "bot_inbox" VALUES(1798540111634,'orbit-api','a1b2c3d4e5f6','5e550001-0000-4000-8000-000000000000','room','null','rt:4','delivered',0,1798540166767,NULL,NULL,0,1798540166767,1798540166767,1798540166767,NULL,NULL,1257,NULL,0,NULL,'{"by":"c1b2c3d4e5f6","chat_title":"Release 1.4 · Pilot","text":""}',0);
INSERT INTO "bot_inbox" VALUES(1798540111635,'orbit-api','a1b2c3d4e5f6','5e550001-0000-4000-8000-000000000000','room','null','rt:5','delivered',0,1798540210767,NULL,NULL,0,1798540210767,1798540221767,1798540221767,NULL,NULL,1236,NULL,0,NULL,'{"by":"owner","chat_title":"Release 1.4 · Pilot","text":""}',0);
INSERT INTO "bot_inbox" VALUES(1798540111636,'orbit-api','b1b2c3d4e5f6','5e550002-0000-4000-8000-000000000000','room','null','rt:6','delivered',0,1798540210767,NULL,NULL,0,1798540210767,1798540221767,1798540221767,NULL,NULL,1669,NULL,0,NULL,'{"by":"owner","chat_title":"Release 1.4 · Sova","text":""}',0);
INSERT INTO "bot_inbox" VALUES(1798540111637,'orbit-api','c1b2c3d4e5f6','5e550003-0000-4000-8000-000000000000','room','null','rt:7','delivered',0,1798540232767,NULL,NULL,0,1798540232767,1798540232767,1798540232767,NULL,NULL,1666,NULL,0,NULL,'{"by":"owner","chat_title":"Release 1.4 · Lira","text":""}',0);
INSERT INTO "bot_inbox" VALUES(1798540111638,'orbit-api','b1b2c3d4e5f6','5e550004-0000-4000-8000-000000000000','room','null','rt:9','delivered',0,1798540397767,NULL,NULL,0,1798540397767,1798540408767,1798540408767,NULL,NULL,1097,NULL,1,NULL,'{"by":"owner","text":""}',0);
CREATE TABLE bot_job_runs (id INTEGER PRIMARY KEY AUTOINCREMENT, job INTEGER NOT NULL, bot TEXT NOT NULL, workspace TEXT NOT NULL, due INTEGER, at INTEGER NOT NULL, how TEXT NOT NULL, status TEXT NOT NULL, kind TEXT, reason TEXT, inbox INTEGER, updated_at INTEGER NOT NULL, told INTEGER NOT NULL DEFAULT 0, turn TEXT, turn_at INTEGER, said TEXT, line TEXT, line_at INTEGER);
INSERT INTO "bot_job_runs" VALUES(1,1,'a1b2c3d4e5f6','orbit-api',1798540359767,1798540419767,'schedule','delivered',NULL,NULL,7,1798540419767,0,NULL,NULL,NULL,NULL,NULL);
CREATE TABLE bot_jobs (id INTEGER PRIMARY KEY AUTOINCREMENT, workspace TEXT NOT NULL, bot TEXT NOT NULL, made_by TEXT NOT NULL, chat TEXT, name TEXT NOT NULL, text TEXT NOT NULL, cron TEXT, at INTEGER, enabled INTEGER NOT NULL DEFAULT 1, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, last_run INTEGER, last_status TEXT, last_kind TEXT, last_at INTEGER, minute INTEGER, moved INTEGER NOT NULL DEFAULT 0, retry_at INTEGER, done INTEGER NOT NULL DEFAULT 0, last_turn TEXT, last_turn_at INTEGER, last_said TEXT, fail_told_at INTEGER, result_to TEXT NOT NULL DEFAULT 'chat');
INSERT INTO "bot_jobs" VALUES(1,'orbit-api','a1b2c3d4e5f6','bot',NULL,'Morning digest','Gather what has changed overnight','0 9 * * *',NULL,1,1798540419767,1798540419767,1,'delivered',NULL,1798540419767,29975673,0,NULL,0,NULL,NULL,NULL,NULL,'chat');
INSERT INTO "bot_jobs" VALUES(2,'orbit-api','a1b2c3d4e5f6','owner',NULL,'Remind of the release','Ask whether 1.4 is out',NULL,1798626819767,1,1798540419767,1798540419767,NULL,NULL,NULL,NULL,29975673,0,NULL,0,NULL,NULL,NULL,NULL,'chat');
INSERT INTO "bot_jobs" VALUES(3,'orbit-api','a1b2c3d4e5f6','bot',NULL,'A single check','Check the queue of the payouts',NULL,1798540359767,1,1798540419767,1798540419767,NULL,NULL,NULL,NULL,29975673,0,NULL,1,NULL,NULL,NULL,NULL,'chat');
CREATE TABLE bot_requests (bot TEXT NOT NULL, epoch TEXT NOT NULL, n INTEGER NOT NULL, workspace TEXT NOT NULL, kind TEXT NOT NULL, chat TEXT NOT NULL, data TEXT NOT NULL, state TEXT NOT NULL, reason TEXT, lim TEXT, asked_at INTEGER NOT NULL, decided_at INTEGER NOT NULL, acted_at INTEGER, answered_at INTEGER, answer TEXT, interrupted INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (bot, epoch, n, asked_at));
CREATE TABLE chat_messages (id TEXT PRIMARY KEY, chat TEXT NOT NULL, seq INTEGER NOT NULL, role TEXT NOT NULL, text TEXT NOT NULL DEFAULT '', attachments TEXT NOT NULL DEFAULT '[]', tools TEXT NOT NULL DEFAULT '[]', tokens_in INTEGER NOT NULL DEFAULT 0, tokens_out INTEGER NOT NULL DEFAULT 0, cost_usd REAL NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, error TEXT);
CREATE TABLE chats (id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', route TEXT NOT NULL, model TEXT NOT NULL, system TEXT NOT NULL DEFAULT '', tools TEXT NOT NULL DEFAULT '{}', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, cost_usd REAL NOT NULL DEFAULT 0, tokens_in INTEGER NOT NULL DEFAULT 0, tokens_out INTEGER NOT NULL DEFAULT 0);
CREATE TABLE flow_chats (
  workspace TEXT NOT NULL, chat TEXT NOT NULL, flow TEXT NOT NULL, run INTEGER NOT NULL, step TEXT NOT NULL,
  made_at INTEGER NOT NULL,
  stop INTEGER NOT NULL DEFAULT 0,                  -- 1: its process is still to be stopped
  kept INTEGER NOT NULL DEFAULT 0,                  -- 1: the owner has written in it, the clean-up leaves it
  PRIMARY KEY (workspace, chat));
CREATE TABLE flow_runs (
  flow TEXT NOT NULL, n INTEGER NOT NULL,
  how TEXT NOT NULL,                                -- manual | schedule (wave 2: webhook | event)
  key TEXT NOT NULL, rev INTEGER NOT NULL,
  state TEXT NOT NULL,                              -- open | done | stopped | failed (closed) | skipped (wave 2: queued)
  why TEXT NOT NULL DEFAULT '', step TEXT NOT NULL DEFAULT '',                           -- of a skipped start: the reason, and the step it is about
  step_name TEXT NOT NULL DEFAULT '', step_kind TEXT NOT NULL DEFAULT '',                -- … as it was called then: an edit may have taken it away since
  more_usd REAL NOT NULL DEFAULT 0,
  started_at INTEGER NOT NULL, ended_at INTEGER, told_at INTEGER,
  dir TEXT NOT NULL DEFAULT '', graph TEXT NOT NULL DEFAULT '',                          -- the run's own copy
  PRIMARY KEY (flow, n));
CREATE TABLE flow_steps (
  flow TEXT NOT NULL, run INTEGER NOT NULL, step TEXT NOT NULL, attempt INTEGER NOT NULL,
  state TEXT NOT NULL, why TEXT NOT NULL DEFAULT '', error TEXT NOT NULL DEFAULT '',
  since INTEGER NOT NULL, next_at INTEGER, begun_at INTEGER NOT NULL, told_at INTEGER,
  tries INTEGER NOT NULL DEFAULT 0,                 -- by themselves, since the owner's last word
  chat TEXT NOT NULL DEFAULT '',
  stage INTEGER NOT NULL DEFAULT 0,                 -- 0 nothing yet | 1 asked for | 2 given
  anchor INTEGER NOT NULL DEFAULT 0,                -- what counts has a higher number in the journal
  worked_s INTEGER NOT NULL DEFAULT 0,
  cost_usd REAL NOT NULL DEFAULT 0, base_usd REAL NOT NULL DEFAULT 0,
  approx INTEGER NOT NULL DEFAULT 0, unpriced INTEGER NOT NULL DEFAULT 0,
  exit TEXT NOT NULL DEFAULT '',
  input TEXT NOT NULL DEFAULT '[]',                 -- [["s2", 1], …]: step and try
  remark TEXT NOT NULL DEFAULT '',
  cut INTEGER NOT NULL DEFAULT 0,                   -- characters of the answer over 200 000: they are not kept
  answer TEXT NOT NULL DEFAULT '');
CREATE TABLE flows (
  id TEXT PRIMARY KEY, workspace TEXT NOT NULL, dir TEXT NOT NULL DEFAULT '', name TEXT NOT NULL,
  rev INTEGER NOT NULL DEFAULT 1, enabled INTEGER NOT NULL DEFAULT 0,
  cron TEXT NOT NULL DEFAULT '',                    -- the expression, only while the start is a schedule
  minute INTEGER,                                   -- the last minute (unix / 60) it was looked at for
  limit_run_usd REAL NOT NULL DEFAULT 0, limit_day_usd REAL NOT NULL DEFAULT 0,          -- 0: none
  updated_at INTEGER NOT NULL,
  graph TEXT NOT NULL);
CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at INTEGER NOT NULL);
INSERT INTO "kv" VALUES('bots','[{"access":{"conversations":"all","selected":[],"write":false},"account":"","agent":"claude","avatar":"face:pilot:blue","budget_day_usd":5.0,"budget_task_usd":1.0,"chat_session":null,"created_at":0,"effort":"","home":"","id":"a1b2c3d4e5f6","max_threads":2,"max_workers":2,"memory":{"compress_in_chat":true,"diary":true,"diary_days":90,"flush":true,"flush_pct":75,"language":"owner","notify_channel":false,"notify_chat":true,"owner_approval":false,"propose_soul":true,"screen":true,"sleep":true,"sleep_apply":"auto","sleep_hour":3,"sleep_idle_pct":70,"sleep_model":"","sleep_when":"night"},"mode":"dispatcher","model":"","name":"Pilot","place":"","requests_allowed":{"jobs":true,"notify":true,"threads":true},"role":"","slug":"pilot","threads":[{"created_at":1798540111,"kind":"room","room":"rm_0123456789ab","session":"5e550001-0000-4000-8000-000000000000","title":"Release 1.4 · Pilot"}],"threads_seq":0,"updated_at":1798540111,"worker_any":false,"worker_effort":"","worker_mode":"auto","worker_model":"","workspace":"orbit-api"},{"access":{"conversations":"all","selected":[],"write":false},"account":"","agent":"claude","avatar":"face:pilot:blue","budget_day_usd":5.0,"budget_task_usd":1.0,"chat_session":null,"created_at":0,"effort":"","home":"","id":"b1b2c3d4e5f6","max_threads":2,"max_workers":2,"memory":{"compress_in_chat":true,"diary":true,"diary_days":90,"flush":true,"flush_pct":75,"language":"owner","notify_channel":false,"notify_chat":true,"owner_approval":false,"propose_soul":true,"screen":true,"sleep":true,"sleep_apply":"auto","sleep_hour":3,"sleep_idle_pct":70,"sleep_model":"","sleep_when":"night"},"mode":"dispatcher","model":"","name":"Sova","place":"","requests_allowed":{"jobs":true,"notify":true,"threads":true},"role":"","slug":"sova","threads":[{"created_at":1798540111,"kind":"room","room":"rm_0123456789ab","session":"5e550002-0000-4000-8000-000000000000","title":"Release 1.4 · Sova"},{"created_at":1798540112,"kind":"room","room":"rm_b","session":"5e550004-0000-4000-8000-000000000000","title":"Digests · Sova"}],"threads_seq":0,"updated_at":1798540112,"worker_any":false,"worker_effort":"","worker_mode":"auto","worker_model":"","workspace":"orbit-api"}]',1798540112);
INSERT INTO "kv" VALUES('settings','{"timezone":"Etc/GMT-2"}',1798540111);
INSERT INTO "kv" VALUES('bot_adapters','{"orbit-api":{"at":1798540111795,"bot_account":0,"bot_copies":0,"bot_host_limit":0,"bot_inbox":1,"bot_inbox_ends":1,"bot_jobs":0,"bot_opened":1,"bot_pause":2,"bot_progress":0,"bot_reports":0,"bot_requests":0,"bot_rooms":1,"engine_switch":1}}',1798540111);
CREATE TABLE notify_outbox (id TEXT PRIMARY KEY, channel TEXT NOT NULL, kind TEXT NOT NULL, payload TEXT NOT NULL, tries INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL, status TEXT NOT NULL, error TEXT, created_at INTEGER NOT NULL, done_at INTEGER);
CREATE TABLE room_feed (room TEXT NOT NULL, n INTEGER NOT NULL, kind TEXT NOT NULL, bot TEXT NOT NULL DEFAULT '', request INTEGER NOT NULL DEFAULT 0, rid TEXT, asked TEXT NOT NULL DEFAULT '[]', text TEXT NOT NULL DEFAULT '', data TEXT NOT NULL DEFAULT '{}', at INTEGER NOT NULL, PRIMARY KEY (room, n));
INSERT INTO "room_feed" VALUES('rm_0123456789ab',1,'owner','',1,'m1','["a1b2c3d4e5f6"]','What keeps 1.4 from going out today?','{"all":false,"files":[{"file":"m1-0.png","mime":"image/png"}],"named":false}',1798540111767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',2,'answer','a1b2c3d4e5f6',1,NULL,'["b1b2c3d4e5f6","c1b2c3d4e5f6"]','The code is ready. We check two places.','{"asks":[{"text":"a double press of “Pay”","to":"b1b2c3d4e5f6"},{"text":"the description of the version","to":"c1b2c3d4e5f6"}],"chat":"5e550001-0000-4000-8000-000000000000","cut":0,"for":[],"late":false,"seq":1,"whole":false}',1798540144767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',3,'answer','b1b2c3d4e5f6',1,NULL,'[]','It goes through once.','{"asks":[],"chat":"5e550002-0000-4000-8000-000000000000","cut":0,"for":[{"by":"a1b2c3d4e5f6","text":"a double press of “Pay”"}],"late":false,"seq":1,"whole":false}',1798540166767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',4,'answer','c1b2c3d4e5f6',1,NULL,'[]','Done, six lines.','{"asks":[],"chat":"5e550003-0000-4000-8000-000000000000","cut":0,"for":[{"by":"a1b2c3d4e5f6","text":"the description of the version"}],"late":false,"seq":1,"whole":false}',1798540166767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',5,'answer','a1b2c3d4e5f6',1,NULL,'[]','It can go out.','{"asks":[],"chat":"5e550001-0000-4000-8000-000000000000","cut":0,"for":[],"late":false,"seq":7,"whole":false}',1798540188767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',6,'owner','',2,'m2','["a1b2c3d4e5f6","b1b2c3d4e5f6","c1b2c3d4e5f6"]','Is everybody here?','{"all":true,"files":[],"named":false}',1798540210767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',7,'answer','a1b2c3d4e5f6',2,NULL,'[]','Here I am.','{"asks":[],"chat":"5e550001-0000-4000-8000-000000000000","cut":0,"for":[],"late":false,"seq":13,"whole":false}',1798540232767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',8,'answer','b1b2c3d4e5f6',2,NULL,'[]','Here I am.','{"asks":[],"chat":"5e550002-0000-4000-8000-000000000000","cut":0,"for":[],"late":false,"seq":7,"whole":false}',1798540232767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',9,'note','c1b2c3d4e5f6',2,NULL,'[]','','{"code":"quiet","why":"","words":""}',1798540243767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',10,'answer','b1b2c3d4e5f6',2,NULL,'[]','And also: the build passed.','{"asks":[],"chat":"5e550002-0000-4000-8000-000000000000","cut":0,"for":[],"late":true,"seq":18,"whole":false}',1798540353767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',11,'owner','',3,'m3','["b1b2c3d4e5f6"]','Assemble the release','{"all":false,"files":[],"named":true}',1798540375767);
INSERT INTO "room_feed" VALUES('rm_b',1,'owner','',4,'b1','["b1b2c3d4e5f6"]','The digest for yesterday','{"all":false,"files":[],"named":false}',1798540397767);
INSERT INTO "room_feed" VALUES('rm_0123456789ab',12,'note','c1b2c3d4e5f6',3,NULL,'[]','','{"code":"gone"}',1798540419767);
INSERT INTO "room_feed" VALUES('rm_b',2,'note','c1b2c3d4e5f6',4,NULL,'[]','','{"code":"gone"}',1798540419767);
CREATE TABLE room_gone (workspace TEXT NOT NULL, chat TEXT NOT NULL, at INTEGER NOT NULL, next_at INTEGER NOT NULL DEFAULT 0, stopped INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (workspace, chat));
INSERT INTO "room_gone" VALUES('orbit-api','5e550003-0000-4000-8000-000000000000',1798540419767,0,0);
CREATE TABLE room_members (room TEXT NOT NULL, bot TEXT NOT NULL, pos INTEGER NOT NULL, chat TEXT, read INTEGER NOT NULL DEFAULT 0, seen_seq INTEGER NOT NULL DEFAULT 0, counted REAL NOT NULL DEFAULT 0, unpriced INTEGER NOT NULL DEFAULT 0, stop_at INTEGER, joined_at INTEGER NOT NULL, left_at INTEGER, kept TEXT, PRIMARY KEY (room, bot));
INSERT INTO "room_members" VALUES('rm_0123456789ab','a1b2c3d4e5f6',0,'5e550001-0000-4000-8000-000000000000',6,18,0.35,0,NULL,1,NULL,NULL);
INSERT INTO "room_members" VALUES('rm_0123456789ab','b1b2c3d4e5f6',1,'5e550002-0000-4000-8000-000000000000',6,18,1.50000000000000022e-01,0,NULL,1,NULL,NULL);
INSERT INTO "room_members" VALUES('rm_0123456789ab','c1b2c3d4e5f6',2,'5e550003-0000-4000-8000-000000000000',6,12,0.1,0,NULL,1,1798540419767,'{"avatar":"face:pilot:blue","name":"Lira","slug":"lira"}');
INSERT INTO "room_members" VALUES('rm_b','b1b2c3d4e5f6',0,'5e550004-0000-4000-8000-000000000000',1,0,0.0,0,1798540419767,1,NULL,NULL);
INSERT INTO "room_members" VALUES('rm_b','c1b2c3d4e5f6',1,NULL,0,0,0.0,0,NULL,1,1798540419767,'{"avatar":"face:pilot:blue","name":"Lira","slug":"lira"}');
INSERT INTO "room_members" VALUES('rm_b','a1b2c3d4e5f6',2,NULL,0,0,0.0,0,NULL,1,NULL,NULL);
CREATE TABLE room_requests (id INTEGER PRIMARY KEY AUTOINCREMENT, room TEXT NOT NULL, state TEXT NOT NULL, why TEXT NOT NULL DEFAULT '', round INTEGER NOT NULL, hands INTEGER NOT NULL, most INTEGER NOT NULL, own TEXT NOT NULL, closed TEXT NOT NULL, held TEXT NOT NULL,
  cost REAL NOT NULL DEFAULT 0, unpriced INTEGER NOT NULL DEFAULT 0, told INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, done_at INTEGER);
INSERT INTO "room_requests" VALUES(1,'rm_0123456789ab','over','',4,2,8,'["a1b2c3d4e5f6"]','[]','[]',0.4,0,2,1798540111767,1798540188767);
INSERT INTO "room_requests" VALUES(2,'rm_0123456789ab','over','',2,0,24,'[]','[]','[]',0.2,0,2,1798540210767,1798540243767);
INSERT INTO "room_requests" VALUES(3,'rm_0123456789ab','limit','day',1,0,8,'["b1b2c3d4e5f6"]','[]','[{"row":11,"by":"owner","to":"b1b2c3d4e5f6"}]',0.0,0,2,1798540375767,1798540375767);
INSERT INTO "room_requests" VALUES(4,'rm_b','open','',1,0,8,'["b1b2c3d4e5f6"]','[]','[]',0.0,0,0,1798540397767,NULL);
CREATE TABLE room_turns (id INTEGER PRIMARY KEY AUTOINCREMENT, request INTEGER NOT NULL, room TEXT NOT NULL, round INTEGER NOT NULL, bot TEXT NOT NULL, caller TEXT NOT NULL, everyone INTEGER NOT NULL, closing INTEGER NOT NULL, pressed INTEGER NOT NULL DEFAULT 0, msgs TEXT NOT NULL, state TEXT NOT NULL, begun INTEGER NOT NULL DEFAULT 0, upto INTEGER, line INTEGER,
  inbox INTEGER, chat TEXT, read_was INTEGER, given_at INTEGER, moved_at INTEGER, waits_since INTEGER, waits_for TEXT, waits_until INTEGER, stop TEXT, from_seq INTEGER, to_seq INTEGER, answers TEXT NOT NULL DEFAULT '[]', at INTEGER NOT NULL, done_at INTEGER);
INSERT INTO "room_turns" VALUES(1,1,'rm_0123456789ab',1,'a1b2c3d4e5f6','owner',0,0,0,'[1]','done',1,1,2,1798540111631,'5e550001-0000-4000-8000-000000000000',0,1798540122767,1798540122767,NULL,NULL,NULL,NULL,1,6,'[]',1798540111767,1798540144767);
INSERT INTO "room_turns" VALUES(2,1,'rm_0123456789ab',2,'b1b2c3d4e5f6','a1b2c3d4e5f6',0,0,0,'[]','done',1,2,3,1798540111632,'5e550002-0000-4000-8000-000000000000',0,1798540144767,1798540144767,NULL,NULL,NULL,NULL,1,6,'[{"by":"a1b2c3d4e5f6","text":"a double press of “Pay”"}]',1798540144767,1798540166767);
INSERT INTO "room_turns" VALUES(3,1,'rm_0123456789ab',2,'c1b2c3d4e5f6','a1b2c3d4e5f6',0,0,0,'[]','done',1,2,4,1798540111633,'5e550003-0000-4000-8000-000000000000',0,1798540144767,1798540144767,NULL,NULL,NULL,NULL,1,6,'[{"by":"a1b2c3d4e5f6","text":"the description of the version"}]',1798540144767,1798540166767);
INSERT INTO "room_turns" VALUES(4,1,'rm_0123456789ab',3,'a1b2c3d4e5f6','c1b2c3d4e5f6',0,0,0,'[]','done',1,4,5,1798540111634,'5e550001-0000-4000-8000-000000000000',1,1798540166767,1798540166767,NULL,NULL,NULL,NULL,7,12,'[]',1798540166767,1798540188767);
INSERT INTO "room_turns" VALUES(5,2,'rm_0123456789ab',1,'a1b2c3d4e5f6','owner',1,0,0,'[6]','done',1,6,7,1798540111635,'5e550001-0000-4000-8000-000000000000',4,1798540221767,1798540221767,NULL,NULL,NULL,NULL,13,18,'[]',1798540210767,1798540232767);
INSERT INTO "room_turns" VALUES(6,2,'rm_0123456789ab',1,'b1b2c3d4e5f6','owner',1,0,0,'[6]','done',1,6,8,1798540111636,'5e550002-0000-4000-8000-000000000000',2,1798540221767,1798540221767,NULL,NULL,NULL,NULL,7,12,'[]',1798540210767,1798540232767);
INSERT INTO "room_turns" VALUES(7,2,'rm_0123456789ab',1,'c1b2c3d4e5f6','owner',1,0,0,'[6]','done',1,6,9,1798540111637,'5e550003-0000-4000-8000-000000000000',2,1798540232767,1798540232767,NULL,NULL,NULL,NULL,7,12,'[]',1798540210767,1798540243767);
INSERT INTO "room_turns" VALUES(8,3,'rm_0123456789ab',1,'b1b2c3d4e5f6','owner',0,0,0,'[11]','done',0,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,'[]',1798540375767,1798540375767);
INSERT INTO "room_turns" VALUES(9,4,'rm_b',1,'b1b2c3d4e5f6','owner',0,0,0,'[1]','sent',1,1,NULL,1798540111638,'5e550004-0000-4000-8000-000000000000',0,1798540408767,1798540408767,NULL,NULL,NULL,NULL,1,NULL,'[]',1798540397767,NULL);
CREATE TABLE rooms (id TEXT PRIMARY KEY, rid TEXT NOT NULL UNIQUE, workspace TEXT NOT NULL, name TEXT NOT NULL, lead TEXT NOT NULL, everyone INTEGER NOT NULL DEFAULT 0, about TEXT NOT NULL DEFAULT '', n INTEGER NOT NULL DEFAULT 0,
  day_usd REAL NOT NULL DEFAULT 0, day TEXT NOT NULL DEFAULT '', day_cost REAL NOT NULL DEFAULT 0, day_more REAL NOT NULL DEFAULT 0, day_unpriced INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
INSERT INTO "rooms" VALUES('rm_0123456789ab','rm_0123456789ab','orbit-api','Release 1.4','a1b2c3d4e5f6',1,'',12,0.2,'2026-12-29',6.00000000000000088e-01,0.1,0,1,1798540419767);
INSERT INTO "rooms" VALUES('rm_b','rm_b','orbit-api','Digests','b1b2c3d4e5f6',0,'',2,0.0,'',0.0,0.0,0,1,1798540419767);
CREATE TABLE runs (id TEXT PRIMARY KEY, routine TEXT, routine_name TEXT, agent TEXT NOT NULL, agent_name TEXT NOT NULL, project TEXT NOT NULL, session TEXT, trigger_kind TEXT NOT NULL, status TEXT NOT NULL, started_at INTEGER NOT NULL, ended_at INTEGER, cost_usd REAL NOT NULL DEFAULT 0, summary TEXT, reason TEXT, prompt TEXT, from_agent TEXT, reply_to TEXT, hops INTEGER NOT NULL DEFAULT 0, attempt INTEGER NOT NULL DEFAULT 0, retry_at INTEGER, retry_of TEXT, extra TEXT, kind TEXT);
CREATE TABLE scheduled (id TEXT PRIMARY KEY, project TEXT NOT NULL, session TEXT NOT NULL, content TEXT NOT NULL, at INTEGER NOT NULL, status TEXT NOT NULL, created_at INTEGER NOT NULL, sent_at INTEGER, error TEXT, note TEXT, inbox INTEGER);
CREATE INDEX runs_started ON runs(started_at DESC);
CREATE INDEX scheduled_at ON scheduled(status, at);
CREATE INDEX chat_messages_chat ON chat_messages(chat, seq);
CREATE INDEX notify_outbox_due ON notify_outbox(status, next_at);
CREATE UNIQUE INDEX bot_inbox_rid ON bot_inbox(bot, request_id);
CREATE INDEX bot_inbox_state ON bot_inbox(state, next_at);
CREATE INDEX bot_requests_ws ON bot_requests(workspace, decided_at);
CREATE INDEX bot_requests_bot ON bot_requests(bot, decided_at);
CREATE INDEX bot_requests_owed ON bot_requests(workspace) WHERE answered_at IS NULL;
CREATE INDEX bot_jobs_bot ON bot_jobs(bot);
CREATE INDEX bot_job_runs_job ON bot_job_runs(job, at);
CREATE INDEX bot_job_runs_bot ON bot_job_runs(bot, at);
CREATE INDEX rooms_ws ON rooms(workspace);
CREATE INDEX room_members_bot ON room_members(bot);
CREATE UNIQUE INDEX room_feed_rid ON room_feed(room, rid) WHERE rid IS NOT NULL;
CREATE INDEX room_feed_request ON room_feed(request);
CREATE UNIQUE INDEX room_requests_open ON room_requests(room) WHERE state = 'open';
CREATE INDEX room_requests_room ON room_requests(room, id);
CREATE INDEX room_turns_request ON room_turns(request);
CREATE INDEX room_turns_inbox ON room_turns(inbox);
CREATE INDEX room_turns_going ON room_turns(room) WHERE state != 'done';
CREATE UNIQUE INDEX flow_runs_key ON flow_runs(flow, key);
CREATE UNIQUE INDEX flow_runs_open ON flow_runs(flow) WHERE state = 'open';
CREATE UNIQUE INDEX flow_steps_key ON flow_steps(flow, run, step, attempt);
CREATE INDEX flow_chats_stop ON flow_chats(stop) WHERE stop = 1;
DELETE FROM "sqlite_sequence";
INSERT INTO "sqlite_sequence" VALUES('bot_inbox',1798540111638);
INSERT INTO "sqlite_sequence" VALUES('room_requests',4);
INSERT INTO "sqlite_sequence" VALUES('room_turns',9);
INSERT INTO "sqlite_sequence" VALUES('bot_jobs',3);
INSERT INTO "sqlite_sequence" VALUES('bot_job_runs',1);
COMMIT;
