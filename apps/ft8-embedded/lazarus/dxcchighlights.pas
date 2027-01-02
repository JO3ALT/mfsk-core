unit DxccHighlights;
{$mode objfpc}{$H+}

interface

uses Classes;

type
  TDxccMark = (dmNone, dmOwnCall, dmNewRow, dmNewTail);
  TDxccPrefixStatus = (psUnknown, psWorked, psNew, psAmbiguous);

  TDxccHighlights = class
  private
    { Prefixes holds a TDxccPrefixStatus, EntityPrefixes a place in Entities. }
    Prefixes, EntityPrefixes, Entities: TStringList;
    { CALL=name for single stations, and NAME=shown name. }
    ExactCalls, ShownNames: TStringList;
    { ENTITY=band for the contacts that were added. }
    BandEntities: TStringList;
    procedure LoadExceptions(const Path: string);
    procedure LoadEntities(const ReferencePath: string);
    function PrefixValue(List: TStringList; const Call: string; MinLength: Integer = 1): PtrInt;
    function StationValue(List: TStringList; const Call: string): PtrInt;
    function StationStatus(const Call: string): TDxccPrefixStatus;
  public
    constructor Create(const ReferencePath, WorkedPath: string);
    destructor Destroy; override;
    { AnyStation gives the mark as if every station were of a new entity. }
    function Classify(const MessageText, OwnCall: string;
      AnyStation: Boolean = False): TDxccMark;
    { The name of the station's DXCC entity, or '' if it is not known. }
    function Entity(const Call: string): string;
    { Path holds lines of CALL,band. }
    procedure LoadContacts(const Path: string);
    procedure AddContact(const Call, Band: string);
    { Whether no contact with the station's entity on Band is known, among others. }
    function NewOnBand(const Call, Band: string): Boolean;
  end;

implementation

uses SysUtils;

function NameKey(const Name: string): string;
var Text: string; Ch: Char;
begin
  Text := UpperCase(Name);
  Text := StringReplace(Text, '&', ' AND ', [rfReplaceAll]);
  Text := StringReplace(Text, 'ISLANDS', 'ISLAND', [rfReplaceAll]);
  Text := StringReplace(Text, ' IS.', ' ISLAND', [rfReplaceAll]);
  Text := StringReplace(Text, ' I.', ' ISLAND', [rfReplaceAll]);
  Text := StringReplace(Text, 'ST. ', 'SAINT ', [rfReplaceAll]);
  Result := '';
  for Ch in Text do
    if Ch in ['A'..'Z', '0'..'9'] then Result := Result + Ch;
end;

function CallText(const Text: string): string;
begin
  Result := UpperCase(Text);
  if (Length(Result) >= 2) and (Result[1] = '<') and (Result[Length(Result)] = '>') then
    Result := Copy(Result, 2, Length(Result) - 2);
end;

function LooksLikeCall(const Text: string): Boolean;
var Ch: Char; HasLetter, HasDigit: Boolean;
begin
  HasLetter := False;
  HasDigit := False;
  for Ch in Text do
  begin
    if not (Ch in ['A'..'Z', '0'..'9', '/']) then Exit(False);
    HasLetter := HasLetter or (Ch in ['A'..'Z']);
    HasDigit := HasDigit or (Ch in ['0'..'9']);
  end;
  Result := (Length(Text) >= 3) and HasLetter and HasDigit;
end;

constructor TDxccHighlights.Create(const ReferencePath, WorkedPath: string);
var
  Reference, Worked, Fields, Parts, Names: TStringList;
  Acquired: array[0..999] of Boolean;
  Line, Prefix, Token: string;
  Code, Index: Integer;
  Status: TDxccPrefixStatus;
begin
  inherited Create;
  Prefixes := TStringList.Create;
  Prefixes.Sorted := True;
  Prefixes.CaseSensitive := True;
  Entities := TStringList.Create;
  EntityPrefixes := TStringList.Create;
  EntityPrefixes.Sorted := True;
  EntityPrefixes.CaseSensitive := True;
  ExactCalls := TStringList.Create;
  ShownNames := TStringList.Create;
  BandEntities := TStringList.Create;
  BandEntities.Sorted := True;
  BandEntities.Duplicates := dupIgnore;
  Entities.Add('');
  LoadExceptions(ExtractFilePath(ReferencePath) + 'dxcc_exceptions.tsv');
  LoadEntities(ReferencePath);
  if not (FileExists(ReferencePath) and FileExists(WorkedPath)) then Exit;
  Reference := TStringList.Create;
  Worked := TStringList.Create;
  Fields := TStringList.Create;
  Parts := TStringList.Create;
  Names := TStringList.Create;
  try
    Reference.LoadFromFile(ReferencePath);
    Worked.LoadFromFile(WorkedPath);
    Fields.StrictDelimiter := True;
    Parts.StrictDelimiter := True;
    Names.Sorted := True;
    Names.Duplicates := dupIgnore;
    for Line in Reference do
    begin
      if (Line = '') or (Line[1] = '#') then Continue;
      Fields.Delimiter := #9;
      Fields.DelimitedText := Line;
      if Fields.Count <> 3 then Continue;
      Code := StrToIntDef(Fields[0], -1);
      if (Code < 0) or (Code > High(Acquired)) then Continue;
      Parts.Delimiter := '|';
      Parts.DelimitedText := Fields[1];
      for Prefix in Parts do Names.AddObject(NameKey(Prefix), TObject(PtrInt(Code)));
    end;
    FillChar(Acquired, SizeOf(Acquired), 0);
    Fields.Delimiter := ',';
    for Line in Worked do
    begin
      Fields.DelimitedText := Line;
      if Fields.Count < 2 then Continue;
      if Pos('(DELETED)', UpperCase(Fields[0])) > 0 then Continue;
      Index := Names.IndexOf(NameKey(Fields[0]));
      // If the reference cannot interpret the worked list, avoid false "new" marks.
      if Index < 0 then Exit;
      Acquired[PtrInt(Names.Objects[Index])] := True;
    end;
    Fields.Delimiter := #9;
    Parts.Delimiter := ',';
    for Line in Reference do
    begin
      if (Line = '') or (Line[1] = '#') then Continue;
      Fields.DelimitedText := Line;
      if Fields.Count <> 3 then Continue;
      Code := StrToIntDef(Fields[0], -1);
      if (Code < 0) or (Code > High(Acquired)) then Continue;
      if Acquired[Code] then Status := psWorked else Status := psNew;
      Parts.DelimitedText := Fields[2];
      for Token in Parts do
      begin
        Prefix := Trim(Token);
        if Prefix = '' then Continue;
        Index := Prefixes.IndexOf(Prefix);
        if Index < 0 then Prefixes.AddObject(Prefix, TObject(PtrInt(Ord(Status))))
        else if PtrInt(Prefixes.Objects[Index]) <> Ord(Status) then
          Prefixes.Objects[Index] := TObject(PtrInt(Ord(psAmbiguous)));
      end;
    end;
  finally
    Names.Free;
    Parts.Free;
    Fields.Free;
    Worked.Free;
    Reference.Free;
  end;
end;

destructor TDxccHighlights.Destroy;
begin
  Prefixes.Free;
  EntityPrefixes.Free;
  Entities.Free;
  ExactCalls.Free;
  ShownNames.Free;
  BandEntities.Free;
  inherited Destroy;
end;

function TDxccHighlights.PrefixValue(List: TStringList; const Call: string;
  MinLength: Integer): PtrInt;
var N, Index, Size: Integer;
begin
  { Only KG4 with two letters is at Guantanamo Bay. The others are in the USA. }
  Size := Pos('/', Call + '/') - 1;
  if (Copy(Call, 1, 3) = 'KG4') and (Size <> 3) and (Size <> 5) then
    Exit(PrefixValue(List, 'K', MinLength));
  for N := Length(Call) downto MinLength do
  begin
    Index := List.IndexOf(Copy(Call, 1, N));
    if Index >= 0 then Exit(PtrInt(List.Objects[Index]));
  end;
  Result := 0;
end;

{ Capitals are hard to read. }
function ShownName(const Name: string): string;
var Word: string;
begin
  Result := '';
  for Word in Name.Split([' ']) do
  begin
    if Result <> '' then Result := Result + ' ';
    if (Result <> '') and ((Word = 'OF') or (Word = 'AND') or (Word = 'THE')) then
      Result := Result + LowerCase(Word)
    else Result := Result + Copy(Word, 1, 1) + LowerCase(Copy(Word, 2, MaxInt));
  end;
end;

{ Lines hold what it applies to, the kind and the name to show. The prefixes go in
  first, and the reference list does not replace them. }
procedure TDxccHighlights.LoadExceptions(const Path: string);
var Lines: TStringList; Line, Key, Shown: string; Fields: TStringArray;
begin
  if not FileExists(Path) then Exit;
  Lines := TStringList.Create;
  try
    Lines.LoadFromFile(Path);
    for Line in Lines do
    begin
      Fields := Line.Split([#9]);
      if (Length(Fields) <> 3) or (Copy(Line, 1, 1) = '#') then Continue;
      Key := UpperCase(Trim(Fields[0]));
      Shown := Trim(Fields[2]);
      if (Key = '') or (Shown = '') then Continue;
      case LowerCase(Trim(Fields[1])) of
        '=': ExactCalls.Values[Key] := Shown;
        'name': ShownNames.Values[Key] := Shown;
        '*':
          if EntityPrefixes.IndexOf(Key) < 0 then
          begin
            Entities.Add(Shown);
            EntityPrefixes.AddObject(Key, TObject(PtrInt(Entities.Count - 1)));
          end;
      end;
    end;
  finally
    Lines.Free;
  end;
end;

procedure TDxccHighlights.LoadEntities(const ReferencePath: string);
var Lines: TStringList; Line, Prefix, Name: string; Fields: TStringArray;
begin
  if not FileExists(ReferencePath) then Exit;
  Lines := TStringList.Create;
  try
    Lines.LoadFromFile(ReferencePath);
    for Line in Lines do
    begin
      Fields := Line.Split([#9]);
      if (Length(Fields) <> 3) or (Copy(Line, 1, 1) = '#') then Continue;
      Name := Fields[1].Split(['|'])[0];
      if ShownNames.IndexOfName(Name) >= 0 then Entities.Add(ShownNames.Values[Name])
      else Entities.Add(ShownName(Name));
      for Prefix in Fields[2].Split([',']) do
      begin
        if Trim(Prefix) = '' then Continue;
        { Where entities share a prefix, such as LU, the first one is the mainland. }
        if EntityPrefixes.IndexOf(Trim(Prefix)) < 0 then
          EntityPrefixes.AddObject(Trim(Prefix), TObject(PtrInt(Entities.Count - 1)));
      end;
    end;
  finally
    Lines.Free;
  end;
end;

function TDxccHighlights.StationStatus(const Call: string): TDxccPrefixStatus;
begin
  Result := TDxccPrefixStatus(StationValue(Prefixes, Call));
end;

{ The digit decides in Russia, whose prefixes are the same in Europe and Asia. }
function RussianEntity(const Call: string): string;
var I: Integer;
begin
  Result := '';
  if (Call = '') or not ((Call[1] = 'R') or (Call[1] = 'U') and (Length(Call) > 1)
    and (Call[2] in ['A'..'I'])) then Exit;
  for I := 2 to Length(Call) do
    if Call[I] in ['0'..'9'] then
    begin
      if Call[I] in ['0', '8', '9'] then Exit('Asiatic Russia');
      if (Call[I] = '2') and (I < Length(Call)) and (Call[I + 1] in ['F', 'K']) then
        Exit('Kaliningrad');
      Exit('European Russia');
    end;
end;

function TDxccHighlights.Entity(const Call: string): string;
begin
  Result := ExactCalls.Values[Call];
  if Result <> '' then Exit;
  Result := RussianEntity(Call);
  if Result <> '' then Exit;
  { MM0 and 2M0 are in Scotland as GM0 is, and so on; 2E0 is England. }
  if (Length(Call) > 2) and (Call[1] in ['M', '2']) and (Call[2] in ['A'..'Z']) then
    Exit(Entity('G' + Copy(Call, 2, MaxInt)));
  Result := Entities[StationValue(EntityPrefixes, Call)];
end;

procedure TDxccHighlights.AddContact(const Call, Band: string);
var Name: string;
begin
  Name := Entity(Call);
  if Name <> '' then BandEntities.Add(Name + '=' + Band);
end;

procedure TDxccHighlights.LoadContacts(const Path: string);
var Lines: TStringList; Line: string; Comma: Integer;
begin
  if not FileExists(Path) then Exit;
  Lines := TStringList.Create;
  try
    Lines.LoadFromFile(Path);
    for Line in Lines do
    begin
      Comma := Pos(',', Line);
      if Comma > 1 then AddContact(Copy(Line, 1, Comma - 1), Copy(Line, Comma + 1, MaxInt));
    end;
  finally
    Lines.Free;
  end;
end;

function TDxccHighlights.NewOnBand(const Call, Band: string): Boolean;
var Name: string; Index: Integer;
begin
  Name := Entity(Call);
  Result := (Name <> '') and (BandEntities.Count > 0)
    and not BandEntities.Find(Name + '=' + Band, Index);
end;

function TDxccHighlights.StationValue(List: TStringList; const Call: string): PtrInt;
var
  Base, Tail, First: string;
  Slash, LastSlash, Digit, Area: Integer;
begin
  Slash := Pos('/', Call);
  if Slash = 0 then Exit(PrefixValue(List, Call));
  Result := PrefixValue(List, Call, Slash + 1);
  if Result <> 0 then Exit;

  Base := Call;
  repeat
    LastSlash := LastDelimiter('/', Base);
    if LastSlash = 0 then Exit(PrefixValue(List, Base));
    Tail := Copy(Base, LastSlash + 1, MaxInt);
    Base := Copy(Base, 1, LastSlash - 1);
    { JA1ABC/01 is a number of the operator, not an area. }
    if (Length(Tail) > 1) and TryStrToInt(Tail, Area) then Tail := 'P';
    if (Tail = 'MM') or (Tail = 'AM') then Exit(0);
  until (Tail <> 'P') and (Tail <> 'M') and (Tail <> 'QRP') and (Tail <> 'QRPP');

  if (Length(Tail) = 1) and TryStrToInt(Tail, Area) then
  begin
    for Digit := Length(Base) downto 1 do
      if Base[Digit] in ['0'..'9'] then
      begin
        Base[Digit] := Tail[1];
        Break;
      end;
    Exit(PrefixValue(List, Base));
  end;
  First := Copy(Base, 1, Pos('/', Base + '/') - 1);
  // In PREFIX/CALL, the trailing component is the complete home call.
  // Otherwise prefer the location after the slash, even if it is call-shaped.
  if not LooksLikeCall(Tail) or (Tail[Length(Tail)] in ['0'..'9'])
      or (LooksLikeCall(First) and not (First[Length(First)] in ['0'..'9'])) then
    Exit(PrefixValue(List, Tail));
  Result := PrefixValue(List, First);
end;

function TDxccHighlights.Classify(const MessageText, OwnCall: string;
  AnyStation: Boolean): TDxccMark;
var
  Words: TStringList;
  First, Sender, Ending: string;
  I: Integer;
begin
  Result := dmNone;
  Words := TStringList.Create;
  try
    ExtractStrings([' ', #9], [], PChar(MessageText), Words);
    if Words.Count < 2 then Exit;
    First := CallText(Words[0]);
    if (OwnCall <> '') and (First = CallText(OwnCall)) then Exit(dmOwnCall);
    if (Prefixes.Count = 0) and not AnyStation then Exit;
    if First = 'CQ' then
    begin
      for I := 1 to Words.Count - 1 do
      begin
        Sender := CallText(Words[I]);
        if LooksLikeCall(Sender) then
        begin
          if AnyStation or (StationStatus(Sender) = psNew) then Result := dmNewRow;
          Exit;
        end;
      end;
    end
    else if LooksLikeCall(First) then
    begin
      Sender := CallText(Words[1]);
      if not LooksLikeCall(Sender) then Exit;
      if not AnyStation and (StationStatus(Sender) <> psNew) then Exit;
      Ending := UpperCase(Words[Words.Count - 1]);
      if (Ending = 'RR73') or (Ending = '73') then Result := dmNewRow
      else Result := dmNewTail;
    end;
  finally
    Words.Free;
  end;
end;

end.
