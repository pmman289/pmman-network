"""Release rollback tests. Docker integration uses a disposable local database."""
from contextlib import ExitStack, redirect_stderr, redirect_stdout
import hashlib
import importlib.util
import io
import sqlite3
import tarfile
from urllib.parse import unquote, urlsplit

import provision
import json
import os
import pathlib
import subprocess
import tempfile
import time
import unittest
import uuid
import sys
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    'activate_server_release', pathlib.Path(__file__).with_name('activate-server-release.py'))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class RollbackTests(unittest.TestCase):
    def test_missing_backup_does_not_modify_database(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(release, 'run') as run:
            root = pathlib.Path(directory)
            for missing in ('postgres.sql', 'postgres-tables.json', 'postgres-sha256.json'):
                (root / 'postgres.sql').write_bytes(b'-- fixture dump\n')
                (root / 'postgres-tables.json').write_text('[]')
                seal(root)
                (root / missing).unlink()
                with self.subTest(missing=missing), self.assertRaises(release.ActivationError):
                    release.restore_postgres(root, 'pmman', 'pmman')
            run.assert_not_called()

    def test_only_new_tables_are_removed_with_quoted_identifiers(self):
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            (root / 'postgres.sql').write_bytes(b'-- fixture dump\n')
            (root / 'postgres-tables.json').write_text(json.dumps(['original']))
            seal(root)
            with patch.object(release, 'public_tables', side_effect=[['original', 'new"table'], ['original']]), \
                    patch.object(release, 'run') as run:
                release.restore_postgres(root, 'pmman', 'pmman')
            calls = [call.args for call in run.call_args_list]
            self.assertEqual(calls[0][-2:], ('stop', 'master'))
            self.assertEqual(len(calls), 2)
            self.assertEqual(calls[1][-5:], ('--single-transaction', '-c',
                             'DROP TABLE public."new""table" CASCADE', '-f', '-'))
            self.assertIn('ON_ERROR_STOP=1', calls[1])

    def test_corrupted_backup_does_not_execute_sql(self):
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            (root / 'postgres.sql').write_bytes(b'-- fixture\n')
            (root / 'postgres-tables.json').write_text('[]')
            seal(root)
            (root / 'postgres.sql').write_bytes(b'changed')
            with patch.object(release, 'run') as run, self.assertRaises(release.ActivationError):
                release.restore_postgres(root, 'pmman', 'pmman')
            run.assert_not_called()

    def test_snapshot_includes_wal_and_restores_only_owned_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            source = root / 'port-forward.db'
            connection = sqlite3.connect(source)
            try:
                connection.execute('PRAGMA journal_mode=WAL')
                connection.execute('PRAGMA wal_autocheckpoint=0')
                connection.execute('CREATE TABLE original(id integer)')
                connection.execute('INSERT INTO original VALUES(7)')
                connection.commit()
                self.assertTrue((root / 'port-forward.db-wal').exists())
                previous = root / 'snapshot'
                files = {'service': root / 'old', 'added': root / 'new'}
                files['service'].write_text('original')
                with patch.object(release, 'ROOT', root):
                    release.snapshot(previous, files)
                backup = sqlite3.connect((previous / 'port-forward.db').as_uri() + '?mode=ro', uri=True)
                try:
                    self.assertEqual(backup.execute('SELECT id FROM original').fetchall(), [(7,)])
                finally:
                    backup.close()
                files['service'].write_text('changed')
                files['added'].write_text('new')
                connection.execute('INSERT INTO original VALUES(8)')
                connection.commit()
                release.restore(previous, files)
                self.assertEqual(files['service'].read_text(), 'original')
                self.assertFalse(files['added'].exists())
                self.assertEqual(connection.execute('SELECT count(*) FROM original').fetchone(), (2,))
                self.assertEqual((previous / 'port-forward.db').stat().st_mode & 0o777, 0o600)
            finally:
                connection.close()

    def test_private_writer_timeout_cleans_up_even_when_docker_stop_times_out(self):
        ident = 'a' * 64
        actions = []
        def run(*args, **kwargs):
            actions.append(args)
            if args[1] == 'stop':
                raise release.CommandTimeout('stop')
            value = ident if len(actions) == 1 else ''
            return subprocess.CompletedProcess(args, 0, value, '')
        with patch.object(release, 'compose', side_effect=release.CommandTimeout('create')), \
                patch.object(release, 'run', side_effect=run), self.assertRaises(release.CommandTimeout):
            release.preflight('2.0.0')
        self.assertEqual(actions[2], ('docker', 'rm', '-f', ident))
        self.assertEqual(actions[0], actions[3])

    def test_missing_writer_acknowledgement_blocks_unsafe_rollback(self):
        with patch.object(release, 'compose', side_effect=release.CommandTimeout('create')), \
                patch.object(release, 'run', return_value=subprocess.CompletedProcess([], 0, '', '')), \
                self.assertRaises(release.CandidateStateUnknown):
            release.preflight('2.0.0')

    def test_upgrade_quiesces_master_before_backup(self):
        events = self.simulate('ok')
        for first, second in [('stop', 'snapshot'), ('snapshot', 'backup'), ('backup', 'install'),
                              ('install', 'preflight'), ('preflight', 'restart'), ('restart', 'healthy')]:
            self.assertLess(events.index(first), events.index(second))
        self.assertNotIn('restore', events)
        self.assertNotIn('migrate', events)

    def test_preflight_failure_restores_database_and_project_before_restart(self):
        events = self.simulate('preflight')
        self.assertLess(events.index('preflight'), events.index('restore-db'))
        self.assertLess(events.index('restore-db'), events.index('restore'))
        self.assertLess(events.index('restore'), events.index('restart'))
        self.assertEqual(events.count('restart'), 1)

    def test_failed_rollback_never_restarts_an_incompatible_master(self):
        events = self.simulate('rollback')
        self.assertIn('restore-db', events)
        self.assertNotIn('restart', events)

    def test_backup_failure_never_promotes_candidate_files(self):
        events = self.simulate('backup')
        self.assertNotIn('install', events)
        self.assertNotIn('restore-db', events)
        self.assertEqual(events.count('restart'), 1)

    def test_public_failure_recreates_stopped_master_or_removes_new_container(self):
        for prior in ('running', 'exited', 'created', None):
            with self.subTest(prior=prior):
                events = self.simulate('public', prior)
                action = 'remove' if prior is None else 'recreate'
                self.assertLess(events.index('healthy'), events.index('stop', events.index('healthy')))
                self.assertLess(events.index('restore-db'), events.index('restore'))
                self.assertLess(events.index('restore'), events.index(action))
                self.assertEqual(events.count('restart'), 2 if prior == 'running' else 1)

    def test_missing_sql_after_public_start_leaves_writers_stopped(self):
        events = self.simulate('missing-sql')
        self.assertEqual(events.count('restart'), 1)
        self.assertEqual(events[-3:], ['stop', 'backup', 'restore-db'])
        self.assertNotIn('restore', events)

    def test_restored_image_mismatch_blocks_restart(self):
        events = self.simulate('wrong-image')
        self.assertIn('recreate', events)
        self.assertEqual(events.count('restart'), 1)

    def test_unknown_or_multiple_previous_masters_are_rejected(self):
        ident = 'a' * 64
        with patch.object(release, 'compose', return_value=subprocess.CompletedProcess([], 0, ident, '')):
            for status in ('restarting', 'paused', 'dead', 'removing'):
                result = subprocess.CompletedProcess([], 0, f'{status} sha256:{ident} False', '')
                with self.subTest(status=status), patch.object(release, 'run', return_value=result), \
                        self.assertRaises(release.ActivationError):
                    release.master_state()
        many = subprocess.CompletedProcess([], 0, ident + '\n' + 'b' * 64, '')
        with patch.object(release, 'compose', return_value=many), self.assertRaises(release.ActivationError):
            release.master_state()

    def simulate(self, failure, prior='running'):
        events = []
        old = 'sha256:' + 'a' * 64
        candidate = 'sha256:' + 'b' * 64
        image = old
        status = prior
        restore_sql = release.restore_postgres
        errors = io.StringIO()

        def command(*args, **kwargs):
            nonlocal status, image
            result = subprocess.CompletedProcess(args, 0, '', '')
            if args[0] == 'systemctl':
                self.assertEqual(args[-1], 'pmman-dev-master.service')
                result.returncode = 1
            if 'ps' in args:
                if '--all' in args:
                    result.stdout = 'f' * 64 if status else ''
                else:
                    result.stdout = 'postgres\n' + ('master\n' if status == 'running' else '')
            if args[:3] == ('docker', 'container', 'inspect'):
                result.stdout = f'{status} {image} False\n'
            if 'psql' in args and 'schema_migrations' in args[-1]:
                result.stdout = 't\n'
            if args[-2:] == ('stop', 'master'):
                events.append('stop')
                status = 'exited'
            if '--no-start' in args:
                self.assertIn('--no-deps', args)
                self.assertIn('--force-recreate', args)
                events.append('recreate')
                status = 'created'
                image = candidate if failure == 'wrong-image' else old
            if args[-3:] == ('rm', '-f', 'master'):
                events.append('remove')
                status = None
            return result

        def step(name):
            def record(*args, **kwargs):
                nonlocal status, image
                events.append(name)
                if name == 'snapshot':
                    args[0].mkdir(parents=True)
                if name == 'restart':
                    status = 'running'
                    if 'restore' not in events:
                        image = candidate
                if name == 'healthy' and args[0] and failure in ('public', 'missing-sql', 'wrong-image'):
                    raise release.ActivationError('injected public failure')
                if name == 'restore-db' and failure == 'missing-sql':
                    restore_sql(*args, **kwargs)
                if name == failure or (failure == 'rollback' and name in ('preflight', 'restore-db')):
                    raise release.ActivationError('injected failure')
            return record

        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            root = pathlib.Path(directory)
            template = root / 'docker-compose.yml'
            template.write_text('test')
            settings = root / '.env'
            settings.write_text('PMMAN_MASTER_PORT=18787\nPMMAN_POSTGRES_PASSWORD=' + uuid.uuid4().hex + '\n')
            stack.enter_context(patch.multiple(release, ROOT=root, BIN_DIR=root / 'bin',
                                BACKUP_ROOT=root / 'backups', COMPOSE_FILE=template, COMPOSE_ENV=settings))
            stack.enter_context(patch.object(release, 'run', side_effect=command))
            stack.enter_context(patch.object(release, 'legacy_migration_completed', return_value=True))
            for function, event in (('snapshot', 'snapshot'), ('backup_postgres', 'backup'),
                                    ('install_payload', 'install'), ('migrate_legacy', 'migrate'),
                                    ('preflight', 'preflight'), ('restart_units', 'restart'),
                                    ('wait_healthy', 'healthy'), ('restore', 'restore'),
                                    ('wait_for_postgres', 'ready'), ('restore_postgres', 'restore-db')):
                stack.enter_context(patch.object(release, function, side_effect=step(event)))
            stack.enter_context(redirect_stderr(errors))
            stack.enter_context(redirect_stdout(io.StringIO()))
            payload = {'releaseVersion': '2.0.0', 'masterImage': {'fileName': 'master.tar'},
                       'nodeResource': {'fileName': 'pmman-node-2.0.0'}}
            if failure != 'ok':
                stack.enter_context(self.assertRaises(release.ActivationError))
            release.publish(root / 'stage', payload, False)
        if failure != 'ok':
            self.assertEqual(json.loads(errors.getvalue())['rolledBack'],
                             failure not in ('rollback', 'missing-sql', 'wrong-image'))
        return events


def seal(root):
    sealed = {name: release.digest(root / name) for name in ('postgres.sql', 'postgres-tables.json')}
    (root / 'postgres-sha256.json').write_text(json.dumps(sealed))


class DeploymentTests(unittest.TestCase):
    def test_upgrade_retains_implicit_network_and_database_pin_on_repeat(self):
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            (root / '.env').write_text('PMMAN_POSTGRES_PASSWORD=' + uuid.uuid4().hex + '\n')
            (root / 'docker-compose.yml').write_text('services:\n  postgres:\n    image: postgres:16.4-alpine\n')
            for _ in range(2):
                _, path = provision.configure(root, pathlib.Path(__file__).resolve().parents[2], {})
                settings = provision.parse_env(path)
                self.assertEqual(settings['PMMAN_COMPOSE_NETWORK_NAME'], 'pmman-network_default')
                self.assertEqual(settings['PMMAN_COMPOSE_NETWORK_EXTERNAL'], 'true')
                self.assertEqual(settings['PMMAN_POSTGRES_IMAGE'], 'postgres:16.4-alpine')

    def test_upgrade_preserves_database_image_and_rejects_unapproved_sources(self):
        with tempfile.TemporaryDirectory() as directory:
            compose = pathlib.Path(directory) / 'docker-compose.yml'
            self.assertEqual(provision.postgres_image({}, compose), 'postgres:16-alpine')
            compose.write_text('services:\n  postgres:\n    image: postgres:16.4-alpine\n    restart: unless-stopped\n')
            self.assertEqual(provision.postgres_image({}, compose), 'postgres:16.4-alpine')
            compose.write_text('services:\n  postgres:\n    image: ${PMMAN_POSTGRES_IMAGE:-postgres:16-alpine}\n')
            self.assertEqual(provision.postgres_image({'PMMAN_POSTGRES_IMAGE':'postgres:16.4-alpine'}, compose),
                             'postgres:16.4-alpine')
            for bad in ('', 'postgres:17-alpine', 'other/postgres:16-alpine', 'postgres:latest'):
                with self.assertRaises(ValueError):
                    provision.postgres_image({'PMMAN_POSTGRES_IMAGE':bad}, compose)

    def test_release_version_matches_node_and_build_constraints(self):
        maximum = '18446744073709551615'
        valid = ('0.0.0', '0.0.0-rc.0.00a.1-z.-', '.'.join([maximum] * 3), '1.2.3-' + '9' * 94)
        invalid = ('', 'a' * 64, '1.2', '01.2.3', '1.02.3', '1.2.03', '1.2.3-rc.01',
                   '1.2.3-rc..2', '1.2.3-rc.', '1.2.3-.a', '1.2.3-', '1.2.3+build',
                   '1.2.3-alpha+build', '1.2.3\n', '１.２.３', '1.2.3-' + '9' * 95,
                   '18446744073709551616.0.0', '0.18446744073709551616.0', '0.0.18446744073709551616')
        for version in (*valid, *invalid):
            with self.subTest(version=version):
                self.assertEqual(release.valid_release_version(version), version in valid)
        for version in (None, 123, [], *invalid):
            with self.subTest(rejected=version), self.assertRaisesRegex(release.ActivationError, 'version'):
                release.validate_release(None, version)
        for version in (valid[-1], invalid[-1]):
            result = subprocess.run([sys.executable, '-B', release.__file__, '--check-version', version],
                                    capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0 if version in valid else 1)

    def test_missing_or_incomplete_configuration_never_bootstraps_an_upgrade(self):
        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            root = pathlib.Path(directory)
            template = root / 'docker-compose.yml'
            settings = root / '.env'
            stack.enter_context(patch.multiple(release, ROOT=root, COMPOSE_FILE=template, COMPOSE_ENV=settings))
            run = stack.enter_context(patch.object(release, 'run'))
            payload = {'releaseVersion': '2.0.0'}
            with self.assertRaisesRegex(release.ActivationError, '--bootstrap'):
                release.publish(root, payload, False)
            self.assertEqual(release.deployment_settings(True), (False, {}))
            for file in (template, settings):
                file.write_text('fixture')
                for bootstrap in (False, True):
                    with self.subTest(file=file, bootstrap=bootstrap), self.assertRaises(release.ActivationError):
                        release.publish(root, payload, bootstrap)
                file.unlink()
            template.write_text('fixture')
            settings.write_text('PMMAN_MASTER_PORT=18787\n')
            with self.assertRaisesRegex(release.ActivationError, 'password'):
                release.publish(root, payload, False)
            run.assert_not_called()

    def test_bootstrap_retry_reuses_complete_private_settings(self):
        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            root = pathlib.Path(directory)
            project = pathlib.Path(__file__).resolve().parents[2]
            image = 'pmman-network/master:1.2.3'
            template, settings = provision.configure(root, project, {'PMMAN_MASTER_IMAGE': image})
            stack.enter_context(patch.multiple(release, ROOT=root, COMPOSE_FILE=template, COMPOSE_ENV=settings))
            original = provision.parse_env(settings)
            self.assertTrue(release.deployment_settings(False) == (True, original))
            retry = root / '.bootstrap-retry.env'
            settings.replace(retry)
            template.unlink()
            with self.assertRaisesRegex(release.ActivationError, '--bootstrap'):
                release.deployment_settings(False)
            self.assertTrue(release.deployment_settings(True) == (False, original))
            provision.configure(root, project, {'PMMAN_MASTER_IMAGE': image})
            self.assertTrue(original == provision.parse_env(settings))
            settings.unlink()
            template.unlink()
            retry.chmod(0o644)
            with self.assertRaises(release.ActivationError):
                release.deployment_settings(True)
            retry.chmod(0o600)
            retry.write_text('PMMAN_MASTER_PORT=18787\n')
            with self.assertRaises(release.ActivationError):
                release.deployment_settings(True)

    def test_explicit_first_install_and_same_version_retry_preserve_migration_inputs(self):
        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            root = pathlib.Path(directory)
            project = pathlib.Path(__file__).resolve().parents[2]
            settings = root / '.env'
            template = root / 'docker-compose.yml'
            retry = root / '.bootstrap-retry.env'
            (root / 'user-registry.json').write_text('{}')
            actions = []

            def command(*args, **kwargs):
                if args[0] == 'systemctl':
                    self.assertEqual(args[-1], release.LEGACY_SERVICE)
                    actions.append(args[1])
                elif args[0] == 'python3':
                    provision.configure(root, project, kwargs['extra_env'])
                else:
                    self.assertEqual(args[0], 'docker')
                return subprocess.CompletedProcess(args, 0, '', '')

            def migrate(values, previous):
                self.assertEqual((previous / 'user-registry.json').read_text(), '{}')
                actions.append('migrate')

            stack.enter_context(patch.multiple(release, ROOT=root, COMPOSE_FILE=template, COMPOSE_ENV=settings,
                                BIN_DIR=root / 'bin', BACKUP_ROOT=root / 'backups', run=command, migrate_legacy=migrate))
            for method in ('install_payload', 'wait_for_postgres', 'backup_postgres', 'restore_postgres',
                           'wait_healthy'):
                stack.enter_context(patch.object(release, method))
            stack.enter_context(patch.object(release, 'legacy_migration_completed', return_value=False))
            stack.enter_context(patch.object(release, 'preflight', side_effect=[release.ActivationError('fail'), None]))
            stack.enter_context(redirect_stderr(io.StringIO()))
            stack.enter_context(redirect_stdout(io.StringIO()))
            payload = {'releaseVersion': '2.0.0', 'masterImage': {'fileName': 'master.tar'},
                       'nodeResource': {'fileName': 'pmman-node-2.0.0'}}
            with self.assertRaisesRegex(release.ActivationError, 'fail'):
                release.publish(root, payload, True)
            self.assertFalse(settings.exists() or template.exists())
            self.assertIn('start', actions)
            self.assertEqual(retry.stat().st_mode & 0o777, 0o600)
            previous = provision.parse_env(retry)
            release.publish(root, payload, True)
            self.assertTrue(previous == provision.parse_env(settings))
            self.assertFalse(retry.exists())
            self.assertEqual(actions.count('migrate'), 2)
            self.assertEqual(actions[-1], 'disable')

    def test_upgrade_cannot_create_a_database_from_copied_configuration(self):
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            template, settings = provision.configure(root, pathlib.Path(__file__).resolve().parents[2], {})
            payload = {'releaseVersion': '2.0.0', 'nodeResource': {'fileName': 'pmman-node-2.0.0'}}
            for running in ('', 'postgres\n'):
                calls = []

                def command(*args, **kwargs):
                    calls.append(args)
                    if args[0] == 'systemctl':
                        return subprocess.CompletedProcess(args, 1, '', '')
                    if 'ps' in args:
                        return subprocess.CompletedProcess(args, 0, running if '--services' in args else '', '')
                    if args[:3] == ('docker', 'volume', 'inspect') or 'psql' in args:
                        return subprocess.CompletedProcess(args, 1, '', '')
                    self.fail('unexpected operation before checking the previous database')

                with self.subTest(running=running), \
                        patch.multiple(release, ROOT=root, COMPOSE_FILE=template, COMPOSE_ENV=settings, run=command), \
                        self.assertRaisesRegex(release.ActivationError, 'schema|volume'):
                    release.publish(root, payload, False)
                self.assertIn('psql' if running else 'volume', calls[-1])

    def test_migration_uses_bound_port_and_does_not_log_credentials(self):
        password = uuid.uuid4().hex + '#@:$/?'
        settings = {'PMMAN_POSTGRES_PASSWORD': password, 'PMMAN_POSTGRES_PORT': '53499'}
        binding = subprocess.CompletedProcess([], 0, '127.0.0.1:53499\n', '')
        failed = subprocess.CompletedProcess([], 1, password, password)
        with patch.object(release, 'compose', return_value=binding), \
                patch.object(release.subprocess, 'run', return_value=failed) as task:
            with self.assertRaises(release.ActivationError) as caught:
                release.migrate_legacy(settings, pathlib.Path('/private/snapshot'))
        argv = task.call_args.args[0]
        self.assertEqual(len(argv), 2)
        self.assertEqual(argv[-1], '/private/snapshot')
        self.assertTrue(password not in repr(argv) and password not in str(caught.exception))
        connection = urlsplit(task.call_args.kwargs['env']['PMMAN_DATABASE_URL'])
        self.assertTrue(unquote(connection.password) == password)
        self.assertEqual(connection.port, 53499)
        self.assertEqual(connection.hostname, '127.0.0.1')

    def test_binding_mismatch_and_failed_audit_query_fail_closed(self):
        binding = subprocess.CompletedProcess([], 0, '0.0.0.0:55432', '')
        with patch.object(release, 'compose', return_value=binding), patch.object(release, 'run') as run:
            with self.assertRaises(release.ActivationError):
                release.migrate_legacy({'PMMAN_POSTGRES_PASSWORD': uuid.uuid4().hex}, pathlib.Path('/tmp'))
            run.assert_not_called()
        with patch.object(release, 'postgres', side_effect=release.ActivationError('SQL unavailable')):
            with self.assertRaises(release.ActivationError):
                release.legacy_migration_completed('user', 'database')

    def test_provision_uses_one_template_and_preserves_deployment_settings(self):
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            helper = root / 'scripts' / 'txgz'
            helper.mkdir(parents=True)
            template = pathlib.Path(__file__).resolve().parents[2] / 'docker-compose.yml'
            (helper / 'docker-compose.yml').write_bytes(template.read_bytes())
            key = uuid.uuid4().hex + '$#:@/%'
            admin = uuid.uuid4().hex
            values = {
                'PMMAN_POSTGRES_PASSWORD': key, 'PMMAN_ADMIN_PASSWORD': admin,
                'PMMAN_POSTGRES_DB': 'isolated', 'PMMAN_POSTGRES_USER': 'qa',
                'PMMAN_POSTGRES_PORT': '50001', 'PMMAN_MASTER_PORT': '50002',
                'PMMAN_POSTGRES_VOLUME_NAME': 'pmman-release-test-pg',
                'PMMAN_COMPOSE_NETWORK_NAME': 'pmman-release-test-net',
                'PMMAN_TRUSTED_PROXY_IPS': '127.0.0.1,::1', 'PMMAN_DATABASE_WORKERS': '2',
                'PMMAN_DATA_ROOT': str(root / 'data'), 'CUSTOM_SETTING': 'unchanged',
            }
            settings = root / '.env'
            settings.write_text(''.join(f'{k}={provision.literal(v)}\n' for k, v in values.items()))
            credentials = root / 'credentials.json'
            original = json.dumps({'admin_user': 'admin', 'admin_password': admin, 'unrelated': True})
            credentials.write_text(original)
            for version in ('1.0.0', '1.0.1'):
                image = f'pmman-network/master:{version}'
                compose, env = provision.configure(root, helper, {'PMMAN_MASTER_IMAGE': image})
                current = provision.parse_env(env)
                self.assertTrue(all(current[k] == v for k, v in values.items()))
                self.assertTrue(unquote(current['PMMAN_POSTGRES_PASSWORD_URL']) == key)
                self.assertEqual(current['PMMAN_MASTER_IMAGE'], image)
                self.assertTrue(credentials.read_text() == original)
                self.assertEqual(current['PMMAN_CLIENT_RELEASE_KEY_FILE'], '/dev/null')
                self.assertEqual(compose.read_text(), template.read_text())
                self.assertEqual(env.stat().st_mode & 0o777, 0o600)
                self.assertEqual(json.loads((root / 'deployment.json').read_text())['backend'],
                                 'http://127.0.0.1:50002')

    def test_malformed_release_names_and_unexpected_image_tags_are_rejected(self):
        for value in ('../foo', '..', '/tmp/file', 'a\\b', 'bad\nname'):
            with self.assertRaises(release.ActivationError):
                release.safe_name(value)
        with tempfile.TemporaryDirectory() as directory:
            stage = pathlib.Path(directory)
            def item(name):
                path = stage / name
                if not path.is_file():
                    path.write_bytes(b'fixture')
                return {'fileName': name, 'size': path.stat().st_size, 'sha256': release.digest(path)}

            def image(tag):
                with tarfile.open(stage / 'pmman-master-1.0.0.tar', 'w') as archive:
                    body = json.dumps([{'RepoTags': [tag]}]).encode()
                    member = tarfile.TarInfo('manifest.json')
                    member.size = len(body)
                    archive.addfile(member, io.BytesIO(body))
                return item('pmman-master-1.0.0.tar')

            manifest = {'schemaVersion': 1, 'releaseVersion': '1.0.0', 'product': 'pmman-network-server',
                        'target': 'x86_64-unknown-linux-musl', 'master': item('pmman-control-plane'),
                        'migrator': item('pmman-migrate'), 'node': item('pmman-node'),
                        'nodeResource': item('pmman-node-1.0.0'),
                        'helpers': [item(h) for h in (*release.HELPERS, 'activate-server-release.py')]}
            for tag in ('pmman-network/master:1.0.0', 'unrelated/image:latest'):
                manifest['masterImage'] = image(tag)
                (stage / 'release.json').write_text(json.dumps(manifest))
                if tag.startswith('pmman-'):
                    self.assertEqual(release.validate_release(stage, '1.0.0'), manifest)
                else:
                    with self.assertRaises(release.ActivationError):
                        release.validate_release(stage, '1.0.0')


@unittest.skipUnless(os.environ.get('PMMAN_RELEASE_DOCKER_TEST') == '1', 'requires local Docker')
class DockerRollbackTests(unittest.TestCase):
    def test_failed_public_switch_restores_exact_prior_master_or_leaves_writers_stopped(self):
        # Two distinct images run only sleep. PostgreSQL and both masters use
        # network_mode=none, no host paths/ports and a disposable data mount.
        project = 'pmman-rollback-test-' + uuid.uuid4().hex[:12]
        candidate = project + ':candidate'
        volume = project + '-pg'
        with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
            root = pathlib.Path(directory)
            template = root / 'docker-compose.yml'
            settings = root / '.env'
            stack.enter_context(patch.multiple(release, ROOT=root, BIN_DIR=root / 'bin',
                                BACKUP_ROOT=root / 'backups', COMPOSE_FILE=template,
                                COMPOSE_ENV=settings, COMPOSE_PROJECT=project))
            template.write_text("""services:
  postgres:
    image: postgres:16-alpine
    pull_policy: never
    network_mode: none
    environment:
      POSTGRES_USER: pmman
      POSTGRES_DB: pmman
      POSTGRES_PASSWORD: ${PMMAN_POSTGRES_PASSWORD}
    volumes: [database:/var/lib/postgresql/data]
  master:
    image: ${PMMAN_MASTER_IMAGE}
    pull_policy: never
    network_mode: none
    tmpfs: [/var/lib/postgresql/data]
    init: true
    stop_grace_period: 1s
    entrypoint: ["/bin/sleep", "600"]
volumes:
  database:
    name: ${PMMAN_POSTGRES_VOLUME_NAME}
""")
            original = ('PMMAN_MASTER_IMAGE=postgres:16-alpine\nPMMAN_MASTER_PORT=18787\n'
                        f'PMMAN_POSTGRES_VOLUME_NAME={volume}\n'
                        'PMMAN_POSTGRES_PASSWORD=' + uuid.uuid4().hex + '\n')
            settings.write_text(original)
            run = release.run
            backup = release.backup_postgres

            def sql(query):
                return release.postgres('psql', 'pmman', 'pmman', '-c', query).stdout.strip()

            def isolated_run(*args, **kwargs):
                if args[0] == 'systemctl':
                    self.assertIn(args[1], ('is-active', 'is-enabled'))
                    return subprocess.CompletedProcess(args, 1, '', '')
                if args[:2] == ('docker', 'load') or args[0] == 'python3':
                    return subprocess.CompletedProcess(args, 0, '', '')
                if args[:3] == ('docker', 'image', 'inspect'):
                    return run(*args[:-1], candidate)
                if args[:2] == ('docker', 'compose'):
                    self.assertIn(project, args)
                elif args[:3] == ('docker', 'volume', 'inspect'):
                    self.assertEqual(args[-1], volume)
                elif args[:3] == ('docker', 'run', '--rm'):
                    self.assertIn(f'source={volume},', args[args.index('--mount') + 1])
                    self.assertIn('readonly', args[args.index('--mount') + 1])
                    self.assertEqual(args[args.index('--network') + 1], 'none')
                else:
                    self.assertEqual(args[:3], ('docker', 'container', 'inspect'))
                return run(*args, **kwargs)

            def install(*args):
                settings.write_text(original.replace('postgres:16-alpine', candidate))

            def preflight(version):
                sql('INSERT INTO original VALUES (8)')

            def fail_public_readiness(version, port):
                current = release.master_state()
                self.assertTrue(current.running)
                self.assertNotEqual(current.image_id, before.image_id)
                raise release.ActivationError('injected readiness failure')

            def backup_with_fault(destination, user, database):
                backup(destination, user, database)
                if case == 'missing-sql' and destination.name != 'failed-candidate':
                    (destination / 'postgres.sql').unlink()

            try:
                # A copied .env on an empty host may name a missing or empty volume.
                config = provision.parse_env(settings)
                with self.assertRaisesRegex(release.ActivationError, 'Missing'):
                    release.require_upgrade_volume(config)
                release.compose('create', '--pull', 'never', 'postgres')
                with self.assertRaisesRegex(release.ActivationError, 'initialized'):
                    release.require_upgrade_volume(config)
                release.restart_units()
                release.wait_for_postgres('pmman', 'pmman')
                with self.assertRaisesRegex(release.ActivationError, 'schema'):
                    release.require_upgrade_schema('pmman', 'pmman')
                sql('CREATE TABLE schema_migrations(version bigint PRIMARY KEY); INSERT INTO schema_migrations VALUES(1)')
                with self.assertRaisesRegex(release.ActivationError, 'schema'):
                    release.require_upgrade_schema('pmman', 'pmman')
                schema = pathlib.Path(__file__).resolve().parents[2] / 'server/src/migrations/001_documents.sql'
                sql(schema.read_text())
                sql('CREATE TABLE original(id int); INSERT INTO original VALUES (7)')
                release.compose('stop', 'master', 'postgres')
                before = release.master_state()
                self.assertFalse(before.running)
                ident = release.compose('ps', '--all', '--quiet', '--no-trunc', 'master').stdout.strip()
                # Derive an image ID from the local fixture only. No build or pull.
                run('docker', 'commit', '--change', 'LABEL test=' + project, ident, candidate)
                payload = {'releaseVersion': '2.0.0', 'masterImage': {'fileName': 'master.tar'},
                           'nodeResource': {'fileName': 'pmman-node-2.0.0'}}
                for case in ('stopped', 'absent', 'missing-sql'):
                    with self.subTest(case=case):
                        if case == 'absent':
                            release.compose('stop', 'master')
                            release.compose('rm', '-f', 'master')
                        elif case == 'missing-sql':
                            release.compose('up', '-d', 'master')
                        errors = io.StringIO()
                        with patch.multiple(release, run=isolated_run, install_payload=install,
                                            legacy_migration_completed=lambda *args: True,
                                            backup_postgres=backup_with_fault, preflight=preflight,
                                            wait_healthy=fail_public_readiness), redirect_stderr(errors), \
                                self.assertRaisesRegex(release.ActivationError, 'injected readiness failure'):
                            release.publish(root / 'unused', payload, False)
                        self.assertEqual(json.loads(errors.getvalue())['rolledBack'], case != 'missing-sql')
                        if case == 'missing-sql':
                            self.assertFalse(release.master_state().running)
                            self.assertEqual(sql('SELECT count(*) FROM original'), '2')
                            continue
                        if case == 'stopped':
                            self.assertFalse(release.compose('ps', '--services', '--status', 'running').stdout.strip())
                            release.compose('start', 'postgres')
                            release.wait_for_postgres('pmman', 'pmman')
                        self.assertEqual(sql('SELECT count(*) FROM original'), '1')
                        self.assertTrue(settings.read_text() == original)
                        if case == 'absent':
                            self.assertIsNone(release.master_state())
                        else:
                            self.assertEqual(release.master_state(), before)
                            release.compose('start', 'master')
                            self.assertEqual(release.master_state(), release.MasterState(before.image_id, True))
            finally:
                release.compose('down', '--volumes')
                if run('docker', 'image', 'ls', '--quiet', candidate).stdout.strip():
                    run('docker', 'image', 'rm', candidate)

    def test_provisioned_compose_resolves_encoded_credentials_and_custom_ports(self):
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            helper = root / 'scripts' / 'txgz'
            helper.mkdir(parents=True)
            template = pathlib.Path(__file__).resolve().parents[2] / 'docker-compose.yml'
            (helper / 'docker-compose.yml').write_bytes(template.read_bytes())
            secret = uuid.uuid4().hex + '$!#:@/%'
            project = 'pmman-template-test-' + uuid.uuid4().hex[:12]
            environment = {
                'PMMAN_COMPOSE_NETWORK_NAME': project + '-control',
                'PMMAN_POSTGRES_VOLUME_NAME': project + '-pg',
                'PMMAN_MASTER_PORT': '50401', 'PMMAN_POSTGRES_PORT': '50402',
                'PMMAN_POSTGRES_PASSWORD': secret, 'PMMAN_DATABASE_WORKERS': '7',
            }
            compose, settings = provision.configure(root, helper, environment)
            rendered = subprocess.run(
                ['docker', 'compose', '--project-name', project,
                 '--env-file', str(settings), '-f', str(compose), 'config', '--format', 'json'],
                env=release.process_environment(), capture_output=True, check=False, timeout=20)
            self.assertEqual(rendered.returncode, 0)
            services = json.loads(rendered.stdout)['services']
            master = services['master']
            postgres = services['postgres']
            self.assertEqual(postgres['image'], 'postgres:16-alpine')
            self.assertEqual(master['environment']['PMMAN_DATABASE_WORKERS'], '7')
            # Compose serializes '$' as '$$' when emitting a reusable config.
            # Compare the value actually received by a networkless one-shot
            # container. No postgres daemon, credential output or host ports.
            override = root / 'probe.yml'
            override.write_text('services:\n  postgres:\n    networks: !reset []\n'
                                '    network_mode: none\n    volumes: !reset []\n')
            command = ['docker', 'compose', '--project-name', project, '--env-file', str(settings),
                       '-f', str(compose), '-f', str(override)]
            try:
                probe = subprocess.run(
                    [*command, 'run', '--rm', '--no-deps', '-T', '--entrypoint', 'sh',
                     'postgres', '-ec', 'printf %s "$POSTGRES_PASSWORD" | sha256sum'],
                    env=release.process_environment(), capture_output=True, check=False, timeout=60)
                self.assertEqual(probe.returncode, 0)
                self.assertTrue(probe.stdout.split()[0] == hashlib.sha256(secret.encode()).hexdigest().encode())
            finally:
                cleanup = subprocess.run([*command, 'down', '--volumes'],
                                         env=release.process_environment(), capture_output=True,
                                         timeout=60, check=False)
                self.assertEqual(cleanup.returncode, 0)
            self.assertTrue(unquote(urlsplit(master['environment']['PMMAN_DATABASE_URL']).password) == secret)
            for service, expected in [(master, '50401'), (postgres, '50402')]:
                self.assertEqual(service['ports'][0]['host_ip'], '127.0.0.1')
                self.assertEqual(str(service['ports'][0]['published']), expected)

    def test_restore_removes_new_schema_and_restores_original_rows(self):
        container = 'pmman-release-test-' + uuid.uuid4().hex[:12]
        real_run = subprocess.run

        def docker(*args, **kwargs):
            return real_run(['docker', *args], check=True, **kwargs)

        def database_command(query):
            return docker('exec', container, 'psql', '-U', 'postgres', '-d', 'pmman',
                          '-At', '-v', 'ON_ERROR_STOP=1', '-c', query,
                          capture_output=True, text=True).stdout.strip()

        def mapped_run(args, **kwargs):
            args = list(args)
            if args[-2:] == ['stop', 'master']:
                return subprocess.CompletedProcess(args, 0, '', '')
            # Only redirect this module's Compose postgres exec to the
            # dedicated container. No production Compose invocation occurs.
            self.assertEqual(args[:2], ['docker', 'compose'])
            marker = args.index('exec')
            self.assertEqual(args[marker:marker + 3], ['exec', '-T', 'postgres'])
            return real_run(['docker', 'exec', '-i', container, *args[marker + 3:]], **kwargs)

        docker('run', '--rm', '-d', '--name', container, '--network', 'none',
               '--tmpfs', '/var/lib/postgresql/data',
               '-e', 'POSTGRES_HOST_AUTH_METHOD=trust', '-e', 'POSTGRES_DB=pmman',
               'postgres:16-alpine', capture_output=True)
        try:
            deadline = time.monotonic() + 30
            while True:
                ready = real_run(['docker', 'exec', container, 'pg_isready',
                                  '-U', 'postgres', '-d', 'pmman', '-h', '127.0.0.1'],
                                 capture_output=True)
                if ready.returncode == 0:
                    break
                if time.monotonic() >= deadline:
                    self.fail('test PostgreSQL did not become ready')
                time.sleep(0.2)
            database_command('CREATE TABLE original(id integer PRIMARY KEY); INSERT INTO original VALUES(7); '
                             'CREATE TABLE schema_migrations(version bigint PRIMARY KEY); '
                             'INSERT INTO schema_migrations VALUES(4)')
            with tempfile.TemporaryDirectory() as directory:
                root = pathlib.Path(directory)
                with patch.object(release.subprocess, 'run', side_effect=mapped_run):
                    release.backup_postgres(root, 'postgres', 'pmman')
                self.assertEqual(json.loads((root / 'postgres-tables.json').read_text()),
                                 ['original', 'schema_migrations'])
                database_command('CREATE TABLE added(id integer REFERENCES original); '
                                 'INSERT INTO added VALUES(7); INSERT INTO original VALUES(8)')
                schema = pathlib.Path(__file__).resolve().parents[2] / 'server/src/migrations/005_address_pools.sql'
                database_command(schema.read_text() + ' INSERT INTO schema_migrations VALUES(5);')
                # A late SQL failure must roll back the cleanup and every row.
                dump = root / 'postgres.sql'
                original = dump.read_bytes()
                dump.write_bytes(original + b'\nSELECT 1/0;\n')
                seal(root)
                with patch.object(release.subprocess, 'run', side_effect=mapped_run), self.assertRaises(release.ActivationError):
                    release.restore_postgres(root, 'postgres', 'pmman')
                self.assertEqual(database_command('SELECT count(*) FROM added'), '1')
                self.assertEqual(database_command('SELECT count(*) FROM original'), '2')
                self.assertEqual(database_command('SELECT max(version) FROM schema_migrations'), '5')
                dump.write_bytes(original)
                seal(root)
                with patch.object(release.subprocess, 'run', side_effect=mapped_run):
                    release.restore_postgres(root, 'postgres', 'pmman')
                self.assertEqual(database_command('SELECT id FROM original ORDER BY id'), '7')
                self.assertEqual(database_command("SELECT count(*) FROM pg_tables "
                                                 "WHERE schemaname='public' AND tablename='added'"), '0')
                self.assertEqual(database_command('SELECT max(version) FROM schema_migrations'), '4')
                self.assertEqual(database_command("SELECT count(*) FROM pg_tables WHERE schemaname='public'"), '2')
        finally:
            docker('rm', '-f', container, capture_output=True)


if __name__ == '__main__':
    unittest.main()
