"""Tests for the Python side of the AI model catalogue."""

import json
import os
import tempfile
import unittest

from engine.utils import ai_models


def entry(model_id, created=None):
    return ai_models.make_entry(model_id, created)


class TestRanking(unittest.TestCase):
    def test_newest_family_wins(self):
        models = [
            entry("gpt-5.4-legacy"),
            entry("gpt-6.1-terra"),
            entry("gpt-6.3-astra"),
            entry("gpt-6.3-sol"),
        ]
        ranked = [model["id"] for model in ai_models.rank_models(models)]
        self.assertEqual(ranked[0], "gpt-6.3-astra")
        self.assertEqual(ranked[1], "gpt-6.3-sol")
        self.assertEqual(ranked[2], "gpt-6.1-terra")

    def test_vision_filter_drops_non_vision_models(self):
        models = [entry("gpt-6.3-astra"), entry("command-a-vision"), entry("grok-9")]
        ranked = ai_models.rank_models(models, vision_required=True)
        self.assertTrue(ranked)
        self.assertTrue(all(model["vision"] for model in ranked))
        self.assertEqual(len(ai_models.rank_models(models, False)), 3)

    def test_non_chat_families_are_excluded(self):
        for model_id in [
            "text-embedding-3-large",
            "whisper-1",
            "tts-1-hd",
            "dall-e-3",
            "omni-moderation-latest",
            "rerank-v3",
            "bge-m3",
        ]:
            self.assertFalse(ai_models.is_chat_model(model_id), model_id)
        for model_id in ["gpt-6.3-astra", "claude-opus-5-5", "gemini-4-carbon"]:
            self.assertTrue(ai_models.is_chat_model(model_id), model_id)

    def test_snapshot_dates_do_not_outrank_families(self):
        self.assertEqual(ai_models.version_tuple("gemini-3.5-flash-lite-0827"), [3, 5])
        self.assertEqual(ai_models.version_tuple("claude-opus-5-5"), [5, 5])
        self.assertEqual(ai_models.version_tuple("command-a-vision"), [])

    def test_ranking_ignores_input_order(self):
        models = [entry("b-2.0"), entry("a-2.0"), entry("c-1.0"), entry("d-2.0")]
        forward = [model["id"] for model in ai_models.rank_models(models)]
        backward = [model["id"] for model in ai_models.rank_models(list(reversed(models)))]
        self.assertEqual(forward, backward)


class TestResolution(unittest.TestCase):
    def setUp(self):
        self.catalog = {
            "version": 1,
            "providers": [
                {
                    "provider": "openai",
                    "fetched_at": 1_000,
                    "source": "https://api.openai.com/v1/models",
                    "models": [entry("gpt-6.3-astra"), entry("gpt-6.1-terra")],
                }
            ],
        }

    def test_explicit_model_wins(self):
        model, source = ai_models.resolve_model(
            "openai",
            configured_model="auto",
            static_default="gpt-6.1-terra",
            catalog=self.catalog,
            explicit="my-model",
            now=1_010,
        )
        self.assertEqual((model, source), ("my-model", ai_models.SOURCE_EXPLICIT))

    def test_fresh_catalogue_supplies_the_model(self):
        model, source = ai_models.resolve_model(
            "openai",
            configured_model="gpt-6.1-terra",
            static_default="gpt-6.1-terra",
            catalog=self.catalog,
            now=1_010,
        )
        self.assertEqual((model, source), ("gpt-6.3-astra", ai_models.SOURCE_DISCOVERED))

    def test_stale_catalogue_falls_back_to_the_default(self):
        model, source = ai_models.resolve_model(
            "openai",
            configured_model="auto",
            static_default="gpt-6.1-terra",
            catalog=self.catalog,
            now=10**9,
        )
        self.assertEqual((model, source), ("gpt-6.1-terra", ai_models.SOURCE_DEFAULT))

    def test_environment_override_beats_discovery(self):
        model, source = ai_models.resolve_model(
            "openai",
            configured_model="gpt-6.3-sol",
            static_default="gpt-6.1-terra",
            catalog=self.catalog,
            now=1_010,
        )
        self.assertEqual((model, source), ("gpt-6.3-sol", ai_models.SOURCE_ENVIRONMENT))

    def test_freshness_needs_models(self):
        self.assertFalse(ai_models.is_fresh({"fetched_at": 1_000, "models": []}, now=1_000))
        self.assertTrue(
            ai_models.is_fresh(
                {"fetched_at": 1_000, "models": [entry("x-1.0")]}, now=1_060, ttl=60
            )
        )


class TestDocument(unittest.TestCase):
    def test_round_trip_and_backup(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "engine", "registry", "ai_models.json")
            catalog = {
                "version": 1,
                "providers": [
                    {
                        "provider": "openai",
                        "fetched_at": 1,
                        "source": "s",
                        "models": [entry("gpt-6.1-terra")],
                    }
                ],
            }
            ai_models.save_catalog(catalog, path)
            self.assertEqual(len(ai_models.load_catalog(path)["providers"]), 1)

            catalog["providers"][0]["models"] = [entry("gpt-6.4-astra")]
            ai_models.save_catalog(catalog, path)
            self.assertTrue(os.path.exists(path + ".bak"))
            reloaded = ai_models.load_catalog(path)
            self.assertEqual(reloaded["providers"][0]["models"][0]["id"], "gpt-6.4-astra")

    def test_corrupt_document_falls_back_to_the_backup(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "ai_models.json")
            with open(path, "w", encoding="utf-8") as handle:
                handle.write("{ not json")
            with open(path + ".bak", "w", encoding="utf-8") as handle:
                json.dump(
                    {
                        "version": 1,
                        "providers": [
                            {"provider": "openai", "fetched_at": 1, "source": "s", "models": []}
                        ],
                    },
                    handle,
                )
            self.assertEqual(len(ai_models.load_catalog(path)["providers"]), 1)


class TestWire(unittest.TestCase):
    def test_listing_urls_follow_the_protocol(self):
        self.assertEqual(
            ai_models.models_url(
                "openai_chat", "https://api.openai.com/v1/chat/completions", "k"
            ),
            "https://api.openai.com/v1/models",
        )
        self.assertEqual(
            ai_models.models_url("anthropic_messages", "https://api.anthropic.com/v1/messages", "k"),
            "https://api.anthropic.com/v1/models",
        )
        self.assertEqual(
            ai_models.models_url("cohere_chat", "https://api.cohere.com/v2/chat", "k"),
            "https://api.cohere.com/v1/models",
        )
        self.assertEqual(
            ai_models.models_url(
                "gemini_generate_content",
                "https://generativelanguage.googleapis.com/v1beta/models",
                "k",
            ),
            "https://generativelanguage.googleapis.com/v1beta/models",
        )
        self.assertEqual(ai_models.models_url("bedrock_converse", "https://bedrock/x", "k"), "")

    def test_response_shapes_per_protocol(self):
        self.assertEqual(
            ai_models.parse_models("openai_chat", {"data": [{"id": "gpt-6.3-astra"}]}),
            ["gpt-6.3-astra"],
        )
        self.assertEqual(
            ai_models.parse_models(
                "gemini_generate_content", {"models": [{"name": "models/gemini-4-carbon"}]}
            ),
            ["gemini-4-carbon"],
        )
        self.assertEqual(
            ai_models.parse_models("cohere_chat", {"models": [{"name": "command-a-vision"}]}),
            ["command-a-vision"],
        )
        self.assertEqual(ai_models.parse_models("openai_chat", {}), [])

    def test_errors_are_redacted(self):
        text = ai_models._redact("Incorrect API key provided: sk-live-0123456789abcdef", "sk-live-0123456789abcdef")
        self.assertNotIn("sk-live", text)
        self.assertIn("<key>", text)


if __name__ == "__main__":
    unittest.main()
