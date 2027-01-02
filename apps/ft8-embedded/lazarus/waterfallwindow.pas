unit WaterfallWindow;
{$mode objfpc}{$H+}

interface

uses Classes, Controls, Forms, Graphics;

type
  TWaterfallForm = class(TForm)
  private const
    // Two 100 ms chunks make one row: 200 ms of sound, analysed every 5 Hz.
    Bins = 561;
    BinHz = 5;
    ChunkSamples = 800;
    AudioSamples = 2 * ChunkSamples;
    HistoryRows = 300;
    SpectrumFloor = -100;
  private
    History: TBitmap;
    Palette: array[Byte] of TColor;
    NewestRow: Integer;
    BoundarySlot: array[0..HistoryRows - 1] of QWord;
    LastSlot: QWord;
    FirstHalf: string;
    FirstHalfSlot: QWord;
    Weights: array[0..AudioSamples - 1] of Double;
    Coefficients: array[0..Bins - 1] of Double;
    SpectrumDb: array[0..Bins - 1] of Double;
    MarkerHz, NoiseFloor, FullScalePower: Double;
    HasSpectrum: Boolean;
    procedure PaintDisplay(Sender: TObject);
  public
    constructor CreateNew(AOwner: TComponent; Num: Integer = 0); override;
    destructor Destroy; override;
    procedure AddPcmHex(const Hex: string; Slot: QWord = 0);
    procedure ShowSnapshot(Bitmap: TBitmap);
    procedure SetMarker(Hz: Double);
  end;

implementation

uses Math, SysUtils, Types;

procedure BuildWaterfallPalette(var Colors: array of TColor);
const
  // Level followed by red, green and blue, from noise to strong signal.
  Stops: array[0..4, 0..3] of Integer = (
    (0, 0, 0, 0), (60, 0, 0, 220), (130, 0, 190, 60),
    (200, 250, 220, 0), (255, 255, 250, 90));
var
  Segment, Level, Span, Offset: Integer;

  function Channel(Index: Integer): Byte;
  begin
    Result := (Stops[Segment, Index] * (Span - Offset) +
      Stops[Segment + 1, Index] * Offset + Span div 2) div Span;
  end;

begin
  for Segment := Low(Stops) to High(Stops) - 1 do
  begin
    Span := Stops[Segment + 1, 0] - Stops[Segment, 0];
    for Level := Stops[Segment, 0] to Stops[Segment + 1, 0] do
    begin
      Offset := Level - Stops[Segment, 0];
      Colors[Level] := RGBToColor(Channel(1), Channel(2), Channel(3));
    end;
  end;
end;

constructor TWaterfallForm.CreateNew(AOwner: TComponent; Num: Integer);
var I: Integer;
  WindowSum: Double;
begin
  inherited CreateNew(AOwner, Num);
  Caption := 'FT8 Waterfall';
  ClientWidth := 780;
  ClientHeight := 460;
  Constraints.MinWidth := 600;
  Constraints.MinHeight := 260;
  DoubleBuffered := True;
  Color := RGBToColor(9, 17, 28);
  OnPaint := @PaintDisplay;
  BuildWaterfallPalette(Palette);
  History := TBitmap.Create;
  History.SetSize(Bins, HistoryRows);
  History.Canvas.Brush.Color := Palette[0];
  History.Canvas.FillRect(0, 0, Bins, HistoryRows);
  WindowSum := 0;
  for I := 0 to High(Weights) do
  begin
    Weights[I] := 0.5 - 0.5 * Cos(2 * Pi * I / High(Weights));
    WindowSum := WindowSum + Weights[I];
  end;
  // The positive-frequency bin of a full-scale sine has half its amplitude.
  FullScalePower := Sqr(32768.0 * WindowSum / 2);
  for I := 0 to High(Coefficients) do
    Coefficients[I] := 2 * Cos(2 * Pi * (200 + I * BinHz) / 8000);
end;

destructor TWaterfallForm.Destroy;
begin
  History.Free;
  inherited Destroy;
end;

procedure TWaterfallForm.AddPcmHex(const Hex: string; Slot: QWord);
var
  Pair: string;
  Samples: array[0..AudioSamples - 1] of Double;
  Power: array[0..Bins - 1] of Byte;
  Histogram: array[0..160] of Integer;
  X, I, Bits, DB, Median, Count: Integer;
  S, Z1, Z2, Coef, BinPower: Double;
  Intensity: Byte;
begin
  if Length(Hex) <> ChunkSamples * 4 then Exit;
  { Recording pauses between slots, so a pair never spans two of them. }
  if (FirstHalf = '') or (FirstHalfSlot <> Slot) then
  begin
    FirstHalf := Hex;
    FirstHalfSlot := Slot;
    Exit;
  end;
  Pair := FirstHalf + Hex;
  FirstHalf := '';
  for I := 0 to High(Samples) do
  begin
    Bits := StrToInt('$' + Copy(Pair, I * 4 + 3, 2) + Copy(Pair, I * 4 + 1, 2));
    if Bits >= 32768 then Dec(Bits, 65536);
    Samples[I] := Bits * Weights[I];
  end;
  FillChar(Histogram, SizeOf(Histogram), 0);
  for X := 0 to High(Power) do
  begin
    Z1 := 0;
    Z2 := 0;
    Coef := Coefficients[X];
    for I := 0 to High(Samples) do
    begin
      S := Samples[I] + Coef * Z1 - Z2;
      Z2 := Z1;
      Z1 := S;
    end;
    BinPower := Sqr(Z1) + Sqr(Z2) - Coef * Z1 * Z2;
    SpectrumDb[X] := EnsureRange(10 * Log10(Max(1E-10, BinPower / FullScalePower)),
      Double(SpectrumFloor), 0.0);
    DB := EnsureRange(Round(10 * Log10(Max(1.0, BinPower))), 0, 160);
    Power[X] := DB;
    Inc(Histogram[DB]);
  end;
  Median := 0;
  Count := Histogram[0];
  while Count < Bins div 2 do
  begin
    Inc(Median);
    Inc(Count, Histogram[Median]);
  end;
  if HasSpectrum then NoiseFloor := 0.85 * NoiseFloor + 0.15 * Median
  else NoiseFloor := Median;
  NewestRow := (NewestRow + HistoryRows - 1) mod HistoryRows;
  BoundarySlot[NewestRow] := 0;
  if (Slot <> 0) and (LastSlot <> 0) and (Slot <> LastSlot) then
    BoundarySlot[NewestRow] := Slot;
  LastSlot := Slot;
  for X := 0 to High(SpectrumDb) do
  begin
    Intensity := EnsureRange(Round((Power[X] - NoiseFloor - 2) * 12), 0, 255);
    History.Canvas.Pixels[X, NewestRow] := Palette[Intensity];
  end;
  HasSpectrum := True;
  Invalidate;
end;

procedure TWaterfallForm.ShowSnapshot(Bitmap: TBitmap);
var X: Integer;
begin
  History.Canvas.StretchDraw(Rect(0, 0, Bins, HistoryRows), Bitmap);
  NewestRow := 0;
  LastSlot := 0;
  FillChar(BoundarySlot, SizeOf(BoundarySlot), 0);
  for X := 0 to High(SpectrumDb) do
    SpectrumDb[X] := SpectrumFloor +
      ((ColorToRGB(History.Canvas.Pixels[X, HistoryRows div 2]) shr 8) and $FF) * 80.0 / 255;
  HasSpectrum := True;
  Invalidate;
end;

procedure TWaterfallForm.SetMarker(Hz: Double);
begin
  if MarkerHz = Hz then Exit;
  MarkerHz := Hz;
  Invalidate;
end;

procedure TWaterfallForm.PaintDisplay(Sender: TObject);
const
  PlotTop = 12;
  PlotBottom = 132;
  WaterfallTop = 157;
var
  X, Y, I, Row, LabelY, BreakY, WidthPx, Bottom: Integer;
  LabelText: string;
begin
  WidthPx := Max(2, ClientWidth);
  Bottom := Max(WaterfallTop + 1, ClientHeight);
  Canvas.Brush.Color := Color;
  Canvas.FillRect(ClientRect);
  BreakY := WaterfallTop + (HistoryRows - NewestRow) * (Bottom - WaterfallTop) div HistoryRows;
  Canvas.CopyRect(Rect(0, WaterfallTop, WidthPx, BreakY), History.Canvas,
    Rect(0, NewestRow, Bins, HistoryRows));
  if NewestRow > 0 then
    Canvas.CopyRect(Rect(0, BreakY, WidthPx, Bottom), History.Canvas,
      Rect(0, 0, Bins, NewestRow));
  Canvas.Pen.Color := RGBToColor(147, 183, 203);
  Canvas.Font.Color := RGBToColor(218, 234, 243);
  for I := 0 to High(BoundarySlot) do
  begin
    Row := (NewestRow + I) mod HistoryRows;
    if BoundarySlot[Row] <> 0 then
    begin
      { This is the first row of the slot. Newer rows are above it, so the line goes
        under it, and the time above the line once there is room. }
      Y := WaterfallTop + (I + 1) * (Bottom - WaterfallTop) div HistoryRows;
      Canvas.Line(0, Y, WidthPx, Y);
      LabelText := Format('%.2d s', [Integer(BoundarySlot[Row] mod 4) * 15]);
      LabelY := Y - Canvas.TextHeight(LabelText) - 1;
      if LabelY >= WaterfallTop then Canvas.TextOut(5, LabelY, LabelText);
    end;
  end;

  Canvas.Font.Color := RGBToColor(177, 200, 216);
  Canvas.Pen.Color := RGBToColor(42, 66, 86);
  for I := 0 to 5 do
  begin
    Y := PlotTop + (PlotBottom - PlotTop) * I div 5;
    Canvas.Line(0, Y, WidthPx, Y);
  end;
  for I := 1 to 6 do
  begin
    X := (I * 500 - 200) * (WidthPx - 1) div 2800;
    Canvas.Line(X, PlotTop, X, PlotBottom);
    LabelText := IntToStr(I * 500) + ' Hz';
    Canvas.TextOut(EnsureRange(X - Canvas.TextWidth(LabelText) div 2, 0,
      Max(0, WidthPx - Canvas.TextWidth(LabelText))), PlotBottom + 4, LabelText);
  end;
  if HasSpectrum then
  begin
    Canvas.Pen.Color := RGBToColor(90, 230, 215);
    Canvas.MoveTo(0, PlotTop + Round(SpectrumDb[0] * (PlotBottom - PlotTop) / SpectrumFloor));
    for I := 1 to High(SpectrumDb) do
      Canvas.LineTo(I * (WidthPx - 1) div High(SpectrumDb),
        PlotTop + Round(SpectrumDb[I] * (PlotBottom - PlotTop) / SpectrumFloor));
  end;
  if (MarkerHz >= 200) and (MarkerHz <= 3000) then
  begin
    X := Round((MarkerHz - 200) * (WidthPx - 1) / 2800);
    Canvas.Pen.Color := RGBToColor(247, 206, 89);
    Canvas.Line(X, PlotTop, X, PlotBottom);
    Canvas.Line(X, WaterfallTop, X, Bottom);
  end;
  Canvas.Brush.Style := bsClear;
  for I := 0 to 5 do
  begin
    Y := PlotTop + (PlotBottom - PlotTop) * I div 5;
    LabelText := IntToStr(SpectrumFloor * I div 5);
    if I = 0 then LabelText := LabelText + ' dBFS';
    Canvas.TextOut(4, Y - Canvas.TextHeight(LabelText) div 2, LabelText);
  end;
  Canvas.Brush.Style := bsSolid;
end;

end.
