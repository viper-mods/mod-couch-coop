// Couch Co-op: Player 2's aim reticle and target highlight (AS3 Scaleform overlay).
//
// Axis-aligned filled rectangles only (no strokes, no curves), built once; each frame changes
// only x, y, scale and visibility. Methods stay small (the game's AS3 verifier refuses big ones).
//
// Build: ./build.sh (Haxe 4 + python3) -> reticle.gfx.

import flash.display.Shape;
import flash.display.Sprite;

class Draw {
	public static function rect(s:Shape, x:Float, y:Float, w:Float, h:Float, color:Int, alpha:Float) {
		s.graphics.beginFill(color, alpha);
		s.graphics.drawRect(x, y, w, h);
		s.graphics.endFill();
	}

	// Crosshair: four ticks around a gap and a centre dot, dark outline under the colour.
	public static function crosshair(color:Int):Shape {
		var s = new Shape();
		rect(s, -15, -2, 10, 4, 0x080A0E, 0.85);
		rect(s, 5, -2, 10, 4, 0x080A0E, 0.85);
		rect(s, -2, -15, 4, 10, 0x080A0E, 0.85);
		rect(s, -2, 5, 4, 10, 0x080A0E, 0.85);
		rect(s, -14, -1, 8, 2, color, 1.0);
		rect(s, 6, -1, 8, 2, color, 1.0);
		rect(s, -1, -14, 2, 8, color, 1.0);
		rect(s, -1, 6, 2, 8, color, 1.0);
		rect(s, -2, -2, 4, 4, 0x080A0E, 0.85);
		rect(s, -1, -1, 2, 2, color, 1.0);
		return s;
	}

	static function corner(s:Shape, sx:Int, sy:Int, color:Int) {
		var x = sx * 22;
		var y = sy * 30;
		rect(s, sx < 0 ? x - 1 : x - 11, y - 1, 12, 4, 0x080A0E, 0.85);
		rect(s, x - 1, sy < 0 ? y - 1 : y - 11, 4, 12, 0x080A0E, 0.85);
		rect(s, sx < 0 ? x : x - 10, y, 10, 2, color, 1.0);
		rect(s, x, sy < 0 ? y : y - 10, 2, 10, color, 1.0);
	}

	// Lock-on brackets: four corners around a person-sized box.
	public static function brackets(color:Int):Shape {
		var s = new Shape();
		corner(s, -1, -1, color);
		corner(s, 1, -1, color);
		corner(s, -1, 1, color);
		corner(s, 1, 1, color);
		rect(s, -2, -2, 4, 4, 0x080A0E, 0.85);
		rect(s, -1, -1, 2, 2, color, 1.0);
		return s;
	}
}

class Overlay extends Sprite {
	// 0: Player 2's reticle (blue), 1: Player 2's locked target (red), 2: target in reach (amber).
	var marks:Array<Shape>;

	public function new() {
		super();
		visible = false;
		marks = [Draw.crosshair(0x3FA9FF), Draw.brackets(0xFF3B30), Draw.brackets(0xFFB020)];
		for (m in marks) {
			m.visible = false;
			addChild(m);
		}
	}

	function place(i:Int, x:Float, y:Float, sc:Float) {
		var m = marks[i];
		m.x = x;
		m.y = y;
		m.scaleX = sc;
		m.scaleY = sc;
		m.visible = true;
	}

	/** "kind,x,y,scalePct;..." (one entry per kind at most). Empty hides everything. */
	@:keep public function setFrame(data:String):Bool {
		var shown = [false, false, false];
		if (data != null && data.length > 0) {
			for (e in data.split(";")) {
				var p = e.split(",");
				if (p.length < 4) continue;
				var k = Std.parseInt(p[0]);
				var x = Std.parseFloat(p[1]);
				var y = Std.parseFloat(p[2]);
				var sc = Std.parseFloat(p[3]);
				if (k == null || k < 0 || k > 2 || !Math.isFinite(x) || !Math.isFinite(y) || !Math.isFinite(sc)) continue;
				if (sc < 40.0) sc = 40.0;
				if (sc > 250.0) sc = 250.0;
				place(k, x, y, sc * 0.01);
				shown[k] = true;
			}
		}
		for (i in 0...3) {
			if (!shown[i]) marks[i].visible = false;
		}
		return true;
	}

	@:keep public function setVisible(on:Bool):Bool {
		visible = on;
		return true;
	}
}

class Main {
	static function main() {
		var o = new Overlay();
		var root:Dynamic = flash.Lib.current;
		root.addChild(o);
		root.setFrame = o.setFrame;
		root.setVisible = o.setVisible;
	}
}
