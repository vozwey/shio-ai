from src.storage import Memory


def test_ids_match_database_after_delete(tmp_path):
    path = str(tmp_path / "m.db")
    memory = Memory(path)
    memory.add("a", "1")
    memory.add("b", "2")
    memory.delete("b")
    memory.add("c", "3")
    assert memory.delete("c")
    assert Memory(path).get_all() == [("a", "1")]
