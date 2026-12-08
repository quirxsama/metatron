import copy
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('metatron', ROOT/'metatron/scripts/metatron.py')
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


ARCHANGELS = {'SCOUT':'URIEL','VISIONARY':'JOPHIEL','ARCHITECT':'RAZIEL','FORGE':'MICHAEL','ORACLE':'GABRIEL','SENTINEL':'RAPHAEL'}

def task(i, deps=(), reads=(), writes=(), role='FORGE'):
    return dict(id=i, role=role, archangel=ARCHANGELS[role], goal='test', depends_on=list(deps), reads=list(reads), writes=list(writes), checks=['test'], skills=[])


def plan(*tasks, parallel=4, budget=12):
    return dict(mode='Standard', max_parallel=parallel, max_dispatches=budget, tasks=list(tasks))


def finish(s, i):
    m.transition(s,'start',i,'handle-'+i)
    m.transition(s,'report',i,'worker evidence')
    m.transition(s,'verify',i,'lead verified')


class Tests(unittest.TestCase):
    def test_example(self):
        p=json.loads((ROOT/'metatron/examples/feature.json').read_text())
        s=m.new_state(p)
        while not m.status(s)['all_verified']:
            r=m.ready(s)
            self.assertTrue(r)
            for i in r:
                finish(s,i)
        self.assertEqual(s['dispatches'],7)

    def test_cycle(self):
        with self.assertRaises(ValueError): m.validate(plan(task('A',['B']),task('B',['A'])))

    def test_unknown_dependency(self):
        with self.assertRaises(ValueError): m.validate(plan(task('A',['B'])))

    def test_duplicate(self):
        with self.assertRaises(ValueError): m.validate(plan(task('A'),task('A')))

    def test_scope_escape(self):
        for p in ('../src','/tmp/a','src/*','src/../secret','./src'):
            with self.subTest(p=p), self.assertRaises(ValueError): m.validate(plan(task('A',writes=[p])))

    def test_readonly(self):
        with self.assertRaises(ValueError): m.validate(plan(task('A',writes=['src'],role='SCOUT')))

    def test_archangel_mapping_required(self):
        t=task('A')
        t['archangel']='URIEL'
        with self.assertRaises(ValueError): m.validate(plan(t))

    def test_roles_catalog(self):
        self.assertEqual(m.ARCHANGELS['ORACLE'], 'GABRIEL')
        self.assertEqual(set(m.ARCHANGELS), m.ROLES)

    def test_doc_only(self):
        with self.assertRaises(ValueError): m.validate(plan(task('A',writes=['src/a.py'],role='ARCHITECT')))

    def test_parallel_disjoint(self):
        s=m.new_state(plan(task('A',writes=['api']),task('B',writes=['ui'])))
        self.assertEqual(m.ready(s),['A','B'])

    def test_conflict(self):
        s=m.new_state(plan(task('A',writes=['src']),task('B',writes=['src/a.py']),task('C',reads=['src/a.py'],role='SCOUT')))
        self.assertEqual(m.ready(s),['A'])
        m.transition(s,'start','A','handle')
        self.assertEqual(m.ready(s),[])
        m.transition(s,'report','A','diff')
        self.assertEqual(m.ready(s),[])
        m.transition(s,'verify','A','check')
        self.assertEqual(m.ready(s),['B'])

    def test_whole_tree_conflict(self):
        self.assertTrue(m.conflict(task('A',reads=['.']),task('B',writes=['src/api'])))
        self.assertFalse(m.overlaps('src/a','src/ab'))

    def test_dependency_and_invalid_transition(self):
        s=m.new_state(plan(task('A'),task('B',['A'])))
        with self.assertRaises(ValueError): m.transition(s,'start','B','fake')
        with self.assertRaises(ValueError): m.transition(s,'verify','A','fake')
        finish(s,'A')
        self.assertEqual(m.ready(s),['B'])

    def test_failure_and_retry(self):
        s=m.new_state(plan(task('A'),task('B',['A'])))
        for n in range(3):
            m.transition(s,'start','A',f'handle-{n}')
            m.transition(s,'fail','A','failure')
            self.assertEqual(m.status(s)['blocked_by_failure'],['B'])
            if n<2: m.transition(s,'retry','A')
        with self.assertRaises(ValueError): m.transition(s,'retry','A')
        self.assertEqual(s['dispatches'],3)

    def test_budget(self):
        s=m.new_state(plan(task('A'),budget=1))
        m.transition(s,'start','A','handle')
        m.transition(s,'fail','A','failure')
        with self.assertRaises(ValueError): m.transition(s,'retry','A')
        self.assertTrue(m.status(s)['budget_exhausted'])

    def test_slots_and_priority(self):
        s=m.new_state(plan(task('A'),task('B'),task('C',['B']),parallel=1))
        self.assertEqual(m.ready(s),['B'])
        m.transition(s,'start','B','handle')
        self.assertEqual(m.ready(s),[])

    def test_duplicate_handle(self):
        s=m.new_state(plan(task('A'),task('B')))
        m.transition(s,'start','A','same')
        with self.assertRaises(ValueError): m.transition(s,'start','B','same')

    def test_state_save(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d)/'state.json'; s=m.new_state(plan(task('A')))
            m.save(p,s,create=True)
            with self.assertRaises(FileExistsError): m.save(p,s,create=True)
            finish(s,'A'); m.save(p,s)
            self.assertTrue(m.status(m.read_json(p))['all_verified'])

    def test_inventory(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d)/'foo'; p.mkdir()
            (p/'SKILL.md').write_text('---\nname: foo\ndescription: >-\n  a description\n  here\nmetadata:\n  version: 2\n---\nbody')
            self.assertEqual(m.inventory([d])[0]['description'],'a description here')

    def test_mode_caps(self):
        with self.assertRaises(ValueError): m.validate(plan(task('A'),parallel=5))

if __name__=='__main__': unittest.main()
